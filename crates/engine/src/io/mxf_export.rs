//! Clip-wrapped, 48 kHz PCM MXF audio delivery.

use super::{
    BOUNCE_BLOCK_FRAMES, BounceFoldDown, BusId, EngineError, MAX_BOUNCE_SECS, Out, Path, PathBuf, Result, Samples, Session, bounce_layout, fill,
    sync_dir,
};
use craft_media::mxf::{self, MxfWriter, PackageIds, Pattern, Rational, SoundDesc, StartTimecode, WriterConfig};
use serde_json::{Value, json};
use soundcraft_dsp::offline::{StreamingResample, resampled_frames};
use soundcraft_time::Range;
use std::{
    io::BufWriter,
    sync::atomic::{AtomicU64, Ordering},
};

const RATE: u32 = 48_000;
const BITS: u32 = 24;
static NEXT_PART: AtomicU64 = AtomicU64::new(0);

pub(crate) fn export(session: &Session, path: &Path, source: Option<BusId>, range: Range) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("PCM MXF export requires the desktop filesystem".into()));
    }
    if !path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|extension| extension.eq_ignore_ascii_case("mxf")) {
        return Err(EngineError::Io("Choose a .mxf destination".into()));
    }
    if range.is_empty() {
        return Err(EngineError::Io("Choose a nonempty range of audio to export".into()));
    }
    if range.len() > session.sample_rate.samples(MAX_BOUNCE_SECS) {
        return Err(EngineError::Io("The PCM MXF range exceeds four hours".into()));
    }
    let stamp = session
        .timecode_start
        .checked_add(range.start)
        .filter(|stamp| *stamp >= 0)
        .ok_or_else(|| EngineError::Io("The MXF audio start must have a nonnegative timecode".into()))?;
    let start_frame = session.frame_rate.frames_at(stamp, session.sample_rate);
    let (num, den) = session.frame_rate.rational();
    let (_, channels, fold, _) = bounce_layout(session, source, BounceFoldDown::Stereo);
    let source_rate = session.sample_rate.hz();
    let frames = resampled_frames(range.len() as u64, source_rate, RATE);
    if frames == 0 {
        return Err(EngineError::Io("The selection is shorter than a 48 kHz sample".into()));
    }

    let (part, file, seed) = ExportFile::open(path)?;
    let name = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Audio mix");
    let mut config = WriterConfig::new(Pattern::OpAtom, Rational::new(RATE as i32, 1), PackageIds::from_seed(&seed, name));
    config.sound.push(SoundDesc { sample_rate: RATE, channels: channels as u32, bits: BITS });
    config.timecode =
        Some(StartTimecode { frames: start_frame, rate: Rational::new(num as i32, den as i32), drop_frame: session.frame_rate.is_drop() });
    config.company = "Craft".into();
    config.product = "SoundCraft".into();
    config.version = env!("CARGO_PKG_VERSION").into();
    let io_error = |error: std::io::Error| EngineError::Io(format!("{}: {error}", path.display()));
    let mut writer = MxfWriter::new(file, config).map_err(io_error)?;
    let mut mix = soundcraft_mix::RangeRender::new(session, source, range, BOUNCE_BLOCK_FRAMES);
    let mut block = vec![Vec::new(); channels];
    let mut resample = StreamingResample::new(source_rate, RATE, channels);
    let mut written = 0;
    let mut push = |channels: &[Vec<f32>]| -> Result<()> {
        writer.push_sound(0, &mxf::encode_pcm(channels, BITS)).map_err(io_error)?;
        written += channels.first().map_or(0, Vec::len) as u64;
        Ok(())
    };
    let mut rendered: Samples = 0;
    while let Some((input, count)) = mix.next_block(session) {
        fill(&mut block, input, count, fold, false, 1.0);
        if let Some(converter) = &mut resample {
            push(&converter.push(&block, count))?;
        } else {
            push(&block)?;
        }
        rendered += count as Samples;
    }
    if let Some(converter) = &mut resample {
        push(&converter.finish())?;
    }
    if rendered != range.len() || written != frames {
        return Err(EngineError::Io("The mix did not cover the requested MXF range".into()));
    }
    let finished = writer.finish().map_err(io_error)?;
    let bytes = part.publish(finished, path)?;
    Ok(json!({"path": path, "bytes": bytes, "sample_rate": RATE, "channels": channels, "frames": frames, "timecode_start_frame": start_frame}))
}

/// A sibling created exclusively before rendering. Publication never replaces an existing file.
struct ExportFile(PathBuf);

impl ExportFile {
    fn open(path: &Path) -> Result<(Self, Out, String)> {
        crate::file_access::check_write(path).map_err(EngineError::Io)?;
        if std::fs::symlink_metadata(path).is_ok() {
            return Err(EngineError::Io(format!("{} already exists; choose a new destination", path.display())));
        }
        let ordinal = NEXT_PART.fetch_add(1, Ordering::Relaxed);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |duration| duration.as_nanos());
        let seed = format!("{}-{now}-{ordinal}", std::process::id());
        let part = path.with_file_name(format!(".soundcraft-{seed}.mxf.part"));
        crate::file_access::check_write(&part).map_err(EngineError::Io)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
        Ok((Self(part), Out::File(BufWriter::with_capacity(1 << 20, file)), seed))
    }

    fn publish(self, out: Out, path: &Path) -> Result<u64> {
        let bytes = out.complete_new(&self.0, path)?;
        drop(self);
        sync_dir(path.parent().unwrap_or(Path::new("")));
        Ok(bytes)
    }
}

impl Drop for ExportFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
