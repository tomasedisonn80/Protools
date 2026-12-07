//! Independent encoders and temporary files fed by one rendered bounce stream.

use craft_audio::{EncodeFormat, EncodeOptions, FileEncoder};
use soundcraft_dsp::meter::LoudnessMeter;
use soundcraft_dsp::offline::{StreamingResample, peak, resampled_frames};

use super::{Bounced, ChannelFormat, EngineError, Out, Path, PathBuf, Result};

/// The result and intended duration of one file in a bounce delivery.
pub struct BounceFile {
    pub path: PathBuf,
    pub sample_rate: u32,
    pub frames: u64,
    pub result: Result<Bounced>,
}

pub struct BounceDelivery {
    pub master: BounceFile,
    pub split: Option<BounceFile>,
    pub companion: Option<BounceFile>,
}

struct PartFile {
    path: PathBuf,
    part: Option<PathBuf>,
    encoder: Option<FileEncoder<Out>>,
}

impl PartFile {
    fn start(path: &Path, options: &EncodeOptions, rate: u32, channels: u16, frames: u64, publish_new: bool) -> Result<Self> {
        let name = path.file_name().map_or_else(|| "bounce".into(), |name| name.to_string_lossy().into_owned());
        let part = path.with_file_name(format!("{name}.part"));
        crate::file_access::check_write(path).map_err(EngineError::Io)?;
        crate::file_access::check_write(&part).map_err(EngineError::Io)?;
        let io_error = |error: &dyn std::fmt::Display| EngineError::Io(format!("{}: {error}", path.display()));
        let out = if publish_new && cfg!(not(target_arch = "wasm32")) {
            Out::create_exclusive(&part)?
        } else {
            Out::create(&part).map_err(|error| io_error(&error))?
        };
        let mut file = Self { path: path.into(), part: Some(part), encoder: None };
        let encoder = FileEncoder::new(out, options, rate, channels).map_err(|error| io_error(&error))?;
        encoder.check_room(frames).map_err(|error| io_error(&error))?;
        let bitrate = encoder.bitrate();
        file.encoder = Some(encoder);
        if options.format == EncodeFormat::Aac
            && let Some(craft_audio::RateControl::Bitrate(want)) = options.rate_control
            && let Some(actual) = bitrate
            && actual != want
        {
            return Err(io_error(&format_args!(
                "AAC cannot encode {} kbit/s at {rate} Hz with {channels} channels. Choose another bitrate.",
                want / 1000
            )));
        }
        Ok(file)
    }

    fn write(&mut self, block: &[Vec<f32>], frames: usize) -> Result<()> {
        if let Some(encoder) = &mut self.encoder {
            encoder.write(block, frames).map_err(|error| EngineError::Io(format!("{}: {error}", self.path.display())))?;
        }
        Ok(())
    }

    fn finish(mut self, publish_new: bool) -> Result<u64> {
        let Some(encoder) = self.encoder.take() else { return Ok(0) };
        let out = encoder.finish().map_err(|error| EngineError::Io(format!("{}: {error}", self.path.display())))?;
        if publish_new {
            // Keep the staged file registered with Drop until exclusive publication is complete.
            let Some(part) = self.part.as_ref() else { return Ok(0) };
            return out.complete_new(part, &self.path);
        }
        let Some(part) = self.part.take() else { return Ok(0) };
        out.complete(&part, &self.path)
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        drop(self.encoder.take());
        if let Some(part) = self.part.take() {
            super::discard_bounce_part(&part);
        }
    }
}

pub(super) struct BounceSink {
    pub path: PathBuf,
    pub rate: u32,
    pub frames: u64,
    publish_new: bool,
    writer: Option<Result<PartFile>>,
    peak: f32,
    meter: LoudnessMeter,
}

impl BounceSink {
    pub fn open(path: &Path, options: &EncodeOptions, rate: u32, channels: u16, frames: u64) -> Self {
        Self::open_mode(path, options, rate, channels, frames, false)
    }

    pub(super) fn open_mode(path: &Path, options: &EncodeOptions, rate: u32, channels: u16, frames: u64, publish_new: bool) -> Self {
        let writer = Some(PartFile::start(path, options, rate, channels, frames, publish_new));
        Self { path: path.into(), rate, frames, publish_new, writer, peak: 0.0, meter: LoudnessMeter::new(rate as f32, usize::from(channels)) }
    }

    pub fn require_open(&mut self) -> Result<()> {
        if matches!(self.writer, Some(Err(_)))
            && let Some(Err(error)) = self.writer.take()
        {
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn abort(&mut self, error: EngineError) {
        self.writer = Some(Err(error));
    }

    pub fn failed(&self) -> bool {
        self.writer.as_ref().is_none_or(Result::is_err)
    }

    pub fn write(&mut self, block: &[Vec<f32>], frames: usize) {
        if frames > 0
            && let Some(Ok(writer)) = &mut self.writer
        {
            match writer.write(block, frames) {
                Ok(()) => {
                    self.peak = self.peak.max(peak(block));
                    self.meter.process(block, frames);
                }
                Err(error) => self.writer = Some(Err(error)),
            }
        }
    }

    pub fn finish(&mut self) -> BounceFile {
        let result = match self.writer.take() {
            Some(Ok(writer)) => writer.finish(self.publish_new),
            Some(Err(error)) => Err(error),
            None => Ok(0),
        }
        .map(|bytes| Bounced {
            bytes,
            peak_db: soundcraft_dsp::gain_to_db(self.peak),
            lufs: self.meter.integrated_lufs(),
            true_peak_db: self.meter.true_peak_db(),
        });
        BounceFile { path: self.path.clone(), sample_rate: self.rate, frames: self.frames, result }
    }
}

pub(super) struct CompanionMp3 {
    pub sink: BounceSink,
    fold_from: Option<ChannelFormat>,
    resample: Option<StreamingResample>,
}

impl CompanionMp3 {
    pub fn open(path: &Path, format: ChannelFormat, channels: usize, rate: u32, frames: u64) -> Self {
        let mp3 = EncodeFormat::Mp3;
        let rates = mp3.sample_rates().unwrap_or(&[48_000]);
        let target = rates.iter().rev().find(|&&candidate| candidate <= rate).copied().unwrap_or(16_000);
        let path = path.with_extension(mp3.extension());
        let channels_out = channels.min(2);
        let frames = resampled_frames(frames, rate, target);
        let sink = BounceSink::open(&path, &EncodeOptions::new(mp3), target, channels_out as u16, frames);
        let fold_from = (channels > 2).then_some(format);
        let resample = StreamingResample::new(rate, target, channels_out);
        Self { sink, fold_from, resample }
    }

    pub fn write(&mut self, block: &[Vec<f32>], frames: usize) {
        if self.sink.failed() {
            return;
        }
        let folded = self.fold_from.map(|layout| soundcraft_mix::fold_down_stereo(layout, block));
        let input = folded.as_deref().unwrap_or(block);
        if let Some(resample) = &mut self.resample {
            let output = resample.push(input, frames);
            self.sink.write(&output, output.first().map_or(0, Vec::len));
        } else {
            self.sink.write(input, frames);
        }
    }

    pub fn finish(&mut self) -> BounceFile {
        if !self.sink.failed()
            && let Some(resample) = &mut self.resample
        {
            let output = resample.finish();
            self.sink.write(&output, output.first().map_or(0, Vec::len));
        }
        self.sink.finish()
    }
}
