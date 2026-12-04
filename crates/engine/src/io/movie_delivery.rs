//! Render selected picture and audio into a QuickTime delivery file.

use super::{BOUNCE_BLOCK_FRAMES, BounceFoldDown, BounceSpan, MAX_BOUNCE_SECS, MoviePart, Out, bounce_layout, fill};
use crate::{EngineError, Result, file_access};
use soundcraft_model::{BusId, ChannelFormat, ClipContent, Session, SourceId, TrackId, TrackKind, VideoSource};
use soundcraft_time::{Range, Samples};
use soundcraft_video::isobmff::{Brand, Mp4Writer, PcmConfig, SampleEntry, TimecodeConfig, TrackConfig, WriteSample, WriterOptions};
use soundcraft_video::{Frame, Movie, aac, fit_size};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

mod burn_timecode;
mod picture_encoder;
use picture_encoder::PictureEncoder;
pub use picture_encoder::{MOVIE_BITRATE_RANGE, MovieColorSpace, MoviePictureCodec};
mod source_picture;
use source_picture::SourcePicture;

const COMMAND: &str = "file.bounce_movie";

#[cfg(all(test, not(target_arch = "wasm32")))]
mod edited_picture_tests;
static NEXT_PART: AtomicU64 = AtomicU64::new(0);

/// Limit the number of independent offline mixes rendered at once.
pub const MAX_MOVIE_AUDIO_STREAMS: usize = 16;

fn bad(why: &str) -> EngineError {
    crate::cmd::bad(COMMAND, why)
}

/// Audio codecs for MOV delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MovieAudioCodec {
    #[default]
    Pcm,
    Aac,
}

impl MovieAudioCodec {
    pub fn id(self) -> &'static str {
        match self {
            Self::Pcm => "pcm",
            Self::Aac => "aac",
        }
    }
}

struct AacDelivery {
    encoder: aac::Encoder,
    /// Encoded audio duration left, including priming but excluding padding at the end.
    samples_left: u64,
}

/// Choices shared by the movie bounce command and progress window.
pub struct MovieBounceOptions {
    pub picture: bool,
    pub source_picture: bool,
    pub burn_timecode: bool,
    pub picture_codec: MoviePictureCodec,
    pub picture_bitrate: Option<u32>,
    pub color_space: Option<MovieColorSpace>,
    pub timecode: bool,
    pub replace: bool,
    pub codec: MovieAudioCodec,
    pub sources: Vec<Option<BusId>>,
}

struct PictureDelivery {
    track: TrackId,
    stream: usize,
    range: Range,
    first: i64,
    next: i64,
    end: i64,
    first_timecode_frame: Option<u32>,
    frame_duration: u32,
    burn_timecode: bool,
    raster: (u32, u32),
    fixed_raster: bool,
    rgba: Vec<u8>,
    encoder: Option<PictureEncoder>,
    movie: Option<(SourceId, Movie)>,
    source_picture: Option<Box<SourcePicture>>,
}

/// Finished picture and audio delivery.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct DeliveredMovie {
    pub bytes: u64,
    pub picture_frames: i64,
    pub audio_samples: Samples,
    pub audio_streams: usize,
    pub range: Range,
    pub first_timecode_frame: Option<u32>,
    pub audio: MovieAudioCodec,
}

/// A cancellable movie render. Each step writes at most a picture or an audio block at a time.
pub struct MovieBounce {
    session: Arc<Session>,
    path: PathBuf,
    mux: Option<Mp4Writer<Out>>,
    part: MoviePart,
    replace: bool,
    picture: Option<Box<PictureDelivery>>,
    audio: Vec<AudioDelivery>,
    codec: MovieAudioCodec,
    range: Range,
}

impl MovieBounce {
    /// Render the chosen mix and optionally the main picture track.
    pub fn new(session: Arc<Session>, path: &Path, requested: Range, opts: MovieBounceOptions) -> Result<Self> {
        if !path.extension().and_then(|s| s.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("mov")) {
            return Err(bad("the movie filename must end in .mov"));
        }
        if opts.burn_timecode && (!opts.picture || opts.source_picture) {
            return Err(bad("timecode burn-in requires rendered picture. Clear source picture to burn timecode into frames"));
        }
        if (!opts.picture || opts.source_picture) && (opts.picture_codec != MoviePictureCodec::Mjpeg || opts.picture_bitrate.is_some()) {
            return Err(bad("picture codec and bitrate require rendered picture"));
        }
        if opts.color_space.is_some() && (!opts.picture || opts.source_picture || opts.picture_codec != MoviePictureCodec::H264) {
            return Err(bad("select rendered H.264 picture to set a video color space"));
        }
        if !(1..=MAX_MOVIE_AUDIO_STREAMS).contains(&opts.sources.len()) {
            return Err(bad("choose between one and sixteen audio mixes"));
        }
        let sr = session.sample_rate;
        file_access::check_write(path).map_err(EngineError::Io)?;
        let destination = super::file_key(path);
        if session.videos.iter().any(|source| super::file_key(Path::new(&source.path)) == destination) {
            return Err(bad("choose a destination separate from the session's picture sources"));
        }
        let id = NEXT_PART.fetch_add(1, Ordering::Relaxed);
        let process = if cfg!(target_arch = "wasm32") { 0 } else { std::process::id() };
        let part_path = path.with_file_name(format!(".soundcraft-movie-{process}-{id}.part"));
        file_access::check_write(&part_path).map_err(EngineError::Io)?;
        let part = MoviePart(part_path);
        let out = Out::create(&part.0).map_err(|err| io_error(path, err))?;
        let mut options = WriterOptions::new(Brand::Mov);
        options.movie_timescale = sr.hz();
        let mut mux = Mp4Writer::new(out, options).map_err(|err| io_error(path, err))?;
        let picture = opts.picture.then(|| PictureDelivery::new(&session, path, requested, &opts, &mut mux)).transpose()?.map(Box::new);
        let range = picture
            .as_ref()
            .map_or_else(|| if requested.is_empty() { Range::new(0, session.content_end().max(1)) } else { requested }, |picture| picture.range);
        if range.is_empty() || range.len() > sr.samples(MAX_BOUNCE_SECS) {
            return Err(bad("choose a delivery range of up to four hours"));
        }
        let audio = opts
            .sources
            .into_iter()
            .map(|source| AudioDelivery::new(&session, path, range, opts.codec, source, &mut mux))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { session, path: path.to_path_buf(), mux: Some(mux), part, replace: opts.replace, picture, audio, codec: opts.codec, range })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn range(&self) -> Range {
        self.range
    }

    pub fn progress(&self) -> f32 {
        let samples: Samples = self.audio.iter().map(|audio| audio.done).sum();
        let audio = samples as f32 / (self.range.len().max(1) as f32 * self.audio.len() as f32);
        self.picture.as_ref().map_or(audio, |picture| {
            let progress = (picture.next - picture.first) as f32 / (picture.end - picture.first).max(1) as f32;
            (progress + audio) * 0.5
        })
    }

    pub fn step(&mut self, mut more: impl FnMut() -> bool) -> Result<Option<DeliveredMovie>> {
        loop {
            let video_at = self.picture.as_ref().and_then(|picture| picture.next_at(&self.session));
            let audio = self.audio.iter_mut().filter(|audio| audio.done < self.range.len()).min_by_key(|audio| audio.done);
            let mux = self.mux.as_mut().ok_or_else(|| bad("movie has already finished"))?;
            if let Some(audio) = audio
                && video_at.is_none_or(|at| self.range.start + audio.done <= at)
            {
                audio.write(&self.session, &self.path, mux)?;
            } else if let (Some(picture), Some(at)) = (&mut self.picture, video_at) {
                picture.write(&self.session, &self.path, mux, at)?;
            } else {
                return self.finish().map(Some);
            }
            if !more() {
                return Ok(None);
            }
        }
    }

    pub fn run(mut self) -> Result<DeliveredMovie> {
        self.step(|| true)?.ok_or_else(|| bad("movie did not finish"))
    }

    fn finish(&mut self) -> Result<DeliveredMovie> {
        let mut mux = self.mux.take().ok_or_else(|| bad("movie has already finished"))?;
        for audio in &mut self.audio {
            audio.finish(&self.path, &mut mux)?;
        }
        let output = mux.finish().map_err(|err| io_error(&self.path, err))?;
        let bytes = if self.replace { output.complete(&self.part.0, &self.path)? } else { output.complete_new(&self.part.0, &self.path)? };
        Ok(DeliveredMovie {
            bytes,
            picture_frames: self.picture.as_ref().map_or(0, |picture| picture.end - picture.first),
            audio_samples: self.range.len(),
            audio_streams: self.audio.len(),
            range: self.range,
            first_timecode_frame: self.picture.as_ref().and_then(|picture| picture.first_timecode_frame),
            audio: self.codec,
        })
    }
}

struct AudioDelivery {
    stream: usize,
    aac: Option<Box<AacDelivery>>,
    mix: soundcraft_mix::RangeRender,
    fold: Option<ChannelFormat>,
    block: Vec<Vec<f32>>,
    done: Samples,
}

impl AudioDelivery {
    fn new(session: &Session, path: &Path, range: Range, codec: MovieAudioCodec, source: Option<BusId>, mux: &mut Mp4Writer<Out>) -> Result<Self> {
        let sr = session.sample_rate;
        let name = match source {
            Some(id) => session.bus(id).ok_or_else(|| bad("an audio mix is unavailable"))?.name.clone(),
            None => "Main Mix".into(),
        };
        let (_, channels, fold, _) = bounce_layout(session, source, BounceFoldDown::Stereo);
        let (mut audio_config, aac) = match codec {
            MovieAudioCodec::Pcm => {
                let pcm = PcmConfig { bits: 16, float: false, big_endian: false, signed: true, channels: channels as u32, sample_rate: sr.as_f64() };
                (TrackConfig::new(SampleEntry::pcm(pcm), sr.hz()), None)
            }
            MovieAudioCodec::Aac => {
                let encoder =
                    aac::Encoder::new(aac::EncoderConfig::cbr(sr.hz(), channels, 96_000 * channels as u32)).map_err(|err| io_error(path, err))?;
                let priming = encoder.priming_samples();
                let mut config = TrackConfig::new(SampleEntry::aac(encoder.audio_specific_config(), channels as u32, sr.hz()), sr.hz());
                config.media_start = Some(i64::from(priming));
                config.roll_distance = Some(-1);
                (config, Some(Box::new(AacDelivery { encoder, samples_left: range.len() as u64 + u64::from(priming) })))
            }
        };

        audio_config.handler_name = Some(name);
        let stream = mux.add_track(audio_config).map_err(|err| io_error(path, err))?;
        let mix = soundcraft_mix::RangeRender::new(session, source, range, BOUNCE_BLOCK_FRAMES);
        Ok(Self { stream, aac, mix, fold, block: vec![Vec::new(); channels], done: 0 })
    }

    fn write(&mut self, session: &Session, path: &Path, mux: &mut Mp4Writer<Out>) -> Result<()> {
        let (chunk, frames) = self.mix.next_block(session).ok_or_else(|| bad("the audio mix ended before the delivery range"))?;
        fill(&mut self.block, chunk, frames, self.fold, false, 1.0);
        if let Some(aac) = &mut self.aac {
            let channels: Vec<&[f32]> = self.block.iter().map(Vec::as_slice).collect();
            let packets = aac.encoder.encode(&channels);
            self.write_aac(path, mux, packets)?;
        } else {
            let mut pcm = Vec::with_capacity(frames * self.block.len() * 2);
            for i in 0..frames {
                for channel in &self.block {
                    let value = (channel[i] * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
                    pcm.extend_from_slice(&value.to_le_bytes());
                }
            }
            mux.write_sample(self.stream, WriteSample { data: &pcm, duration: frames as u32, composition_offset: 0, is_sync: true })
                .map_err(|err| io_error(path, err))?;
        }
        self.done += frames as Samples;
        Ok(())
    }

    fn write_aac(&mut self, path: &Path, mux: &mut Mp4Writer<Out>, packets: Vec<Vec<u8>>) -> Result<()> {
        let aac = self.aac.as_mut().ok_or_else(|| bad("movie has no AAC encoder"))?;
        for packet in packets {
            let duration = aac.samples_left.min(aac::FRAME_LEN as u64) as u32;
            if duration > 0 {
                mux.write_sample(self.stream, WriteSample { data: &packet, duration, composition_offset: 0, is_sync: true })
                    .map_err(|err| io_error(path, err))?;
                aac.samples_left -= u64::from(duration);
            }
        }
        Ok(())
    }

    fn finish(&mut self, path: &Path, mux: &mut Mp4Writer<Out>) -> Result<()> {
        if let Some(aac) = &mut self.aac {
            let packets = aac.encoder.flush();
            self.write_aac(path, mux, packets)?;
            if self.aac.as_ref().is_some_and(|aac| aac.samples_left != 0) {
                return Err(bad("AAC did not cover the delivery range"));
            }
        }
        Ok(())
    }
}

impl PictureDelivery {
    fn new(session: &Session, path: &Path, requested: Range, opts: &MovieBounceOptions, mux: &mut Mp4Writer<Out>) -> Result<Self> {
        let overlaps = |clip: &soundcraft_model::Clip| clip.is_video() && !clip.muted && (requested.is_empty() || clip.range().overlaps(&requested));
        let main = crate::cmd::main_video_track(session);
        let track = session
            .tracks
            .iter()
            .find(|track| {
                track.kind == TrackKind::Video && !track.inactive && main.is_none_or(|id| id == track.id) && track.clips().iter().any(overlaps)
            })
            .ok_or_else(|| bad("there is no picture on the main video track in this range"))?;
        let picture_track = track.id;
        let first_clip = track.clips().iter().find(|clip| overlaps(clip)).ok_or_else(|| bad("there is no picture in this range"))?;
        let source = first_clip.video_source().and_then(|id| session.video(id)).ok_or_else(|| bad("picture source is unavailable"))?;
        let source_id = source.id;
        let requested = if requested.is_empty() {
            let end = track.clips().iter().filter(|clip| overlaps(clip)).map(soundcraft_model::Clip::end).max().unwrap_or(first_clip.end());
            Range::new(first_clip.start, end)
        } else {
            requested
        };
        let range = BounceSpan::new(requested, session, true).delivery;
        let sr = session.sample_rate;
        if range.is_empty() || range.len() > sr.samples(MAX_BOUNCE_SECS) {
            return Err(bad("choose a picture range of up to four hours"));
        }
        let rate = session.frame_rate;
        let origin = session.timecode_start;
        let first = rate.frames_at(range.start.saturating_add(origin), sr);
        let end = rate.frames_at((range.end - 1).saturating_add(origin), sr).saturating_add(1);
        let (timescale, picture_duration) = rate.rational();
        let (timescale, picture_duration) = (timescale as u32, picture_duration as u32);
        let first_timecode_frame = if opts.timecode {
            Some(i32::try_from(first).ok().filter(|&frame| frame >= 0).ok_or_else(|| bad("the first timecode frame is outside the MOV range"))? as u32)
        } else {
            None
        };
        let mut movie = None;
        let mut encoder = None;
        let mut source_picture = None;
        let mut raster = (0, 0);
        let fixed_raster = crate::cmd::picture_raster(session);
        let entry = if opts.source_picture {
            if fixed_raster.is_some() {
                return Err(bad("clear the fixed picture raster or render the picture to use that raster"));
            }
            if requested != first_clip.range()
                || range != requested
                || first_clip.source_offset() != 0
                || track.clips().iter().filter(|clip| overlaps(clip)).count() != 1
            {
                return Err(bad("source picture needs one untrimmed clip and a full, frame-aligned selection without cuts or gaps"));
            }
            let (reader, entry) = SourcePicture::new(source, timescale, picture_duration, end - first)?;
            source_picture = Some(Box::new(reader));
            entry
        } else {
            let decoder = open_picture(source)?;
            let info = decoder.info();
            raster = fixed_raster.unwrap_or_else(|| fit_size(display_width(info.width, info.pixel_aspect), info.height, 1920, 1080));
            if opts.burn_timecode && (raster.0 < 64 || raster.1 < 12) {
                let scale = 64_u32.div_ceil(raster.0).max(12_u32.div_ceil(raster.1));
                raster = (raster.0 * scale, raster.1 * scale);
                if raster.0 > 1920 || raster.1 > 1080 {
                    return Err(bad("picture aspect ratio leaves too little room for timecode burn-in"));
                }
            }
            if opts.picture_codec == MoviePictureCodec::H264 {
                raster = (raster.0.next_multiple_of(2), raster.1.next_multiple_of(2));
            }
            movie = Some((source_id, decoder));
            let (picture_encoder, entry) =
                PictureEncoder::new(opts.picture_codec, opts.picture_bitrate, opts.color_space, raster, (timescale, picture_duration), path)?;
            encoder = Some(picture_encoder);
            entry
        };
        let stream = mux.add_track(TrackConfig::new(entry, timescale)).map_err(|err| io_error(path, err))?;
        if let Some(start_frame) = first_timecode_frame {
            let tmcd = TimecodeConfig {
                flags: u32::from(rate.is_drop()),
                timescale,
                frame_duration: picture_duration,
                frames_per_second: rate.nominal() as u8,
                ..TimecodeConfig::default()
            };
            mux.add_timecode_track(stream, tmcd, start_frame).map_err(|err| io_error(path, err))?;
        }
        Ok(Self {
            track: picture_track,
            stream,
            range,
            first,
            next: first,
            end,
            first_timecode_frame,
            frame_duration: picture_duration,
            burn_timecode: opts.burn_timecode,
            raster,
            fixed_raster: fixed_raster.is_some(),
            rgba: vec![0; raster.0 as usize * raster.1 as usize * 4],
            encoder,
            movie,
            source_picture,
        })
    }

    fn next_at(&self, session: &Session) -> Option<Samples> {
        (self.next < self.end).then(|| session.frame_rate.samples_at_frame(self.next, session.sample_rate).saturating_sub(session.timecode_start))
    }

    fn frame_at(&mut self, session: &Session, path: &Path, at: Samples) -> Result<Option<(Arc<Frame>, f64)>> {
        let Some((source, secs)) = session.track(self.track).and_then(|track| {
            track.clips().iter().find_map(|clip| {
                if !clip.muted
                    && clip.range().contains(at)
                    && let ClipContent::Video { source, offset } = clip.content
                {
                    Some((source, session.sample_rate.seconds(at.saturating_sub(clip.start).saturating_add(offset))))
                } else {
                    None
                }
            })
        }) else {
            return Ok(None);
        };
        if self.movie.as_ref().is_none_or(|(id, _)| *id != source) {
            let source = session.video(source).ok_or_else(|| bad("picture source is unavailable"))?;
            self.movie = Some((source.id, open_picture(source)?));
        }
        let (_, movie) = self.movie.as_mut().ok_or_else(|| bad("picture decoder is unavailable"))?;
        let aspect = movie.info().pixel_aspect;
        Ok(Some((movie.frame_at(secs).map_err(|err| io_error(path, err))?, aspect)))
    }

    fn write(&mut self, session: &Session, path: &Path, mux: &mut Mp4Writer<Out>, at: Samples) -> Result<()> {
        let (packet, is_sync) = match &self.source_picture {
            Some(source) => source.packet((self.next - self.first) as usize)?,
            None => self.encode(session, path, at)?,
        };
        mux.write_sample(self.stream, WriteSample { data: &packet, duration: self.frame_duration, composition_offset: 0, is_sync })
            .map_err(|err| io_error(path, err))?;
        self.next += 1;
        Ok(())
    }

    fn encode(&mut self, session: &Session, path: &Path, at: Samples) -> Result<(Vec<u8>, bool)> {
        let (width, height) = self.raster;
        let frame = self.frame_at(session, path, at)?;
        let encoder = self.encoder.as_mut().ok_or_else(|| bad("picture encoder is unavailable"))?;
        let index = self.next - self.first;
        if !self.burn_timecode
            && let Some((frame, aspect)) = &frame
            && frame.width == width
            && frame.height == height
            && *aspect == 1.0
        {
            return encoder.encode(path, self.raster, &frame.rgba, index);
        }
        if let Some((frame, aspect)) = frame {
            frame.letterbox_into(aspect, self.raster, self.fixed_raster, &mut self.rgba).map_err(|error| io_error(path, error))?;
        } else {
            self.rgba.fill(0);
        }
        if self.burn_timecode {
            let label = session.format_position(at, soundcraft_time::TimeFormat::Timecode);
            burn_timecode::draw(&mut self.rgba, self.raster, &label);
        }
        encoder.encode(path, self.raster, &self.rgba, index)
    }
}

fn display_width(width: u32, pixel_aspect: f64) -> u32 {
    (f64::from(width) * pixel_aspect).round().max(1.0) as u32
}

fn open_picture(source: &VideoSource) -> Result<Movie> {
    let path = Path::new(&source.path);
    if let Some(reason) = &source.offline {
        return Err(io_error(path, reason));
    }
    #[cfg(not(target_arch = "wasm32"))]
    let movie = {
        let (file, _) = super::open_checked_file(path)?;
        Movie::open_source(Arc::new(file))
    };
    #[cfg(target_arch = "wasm32")]
    let movie = Movie::open(super::read_file(path)?);
    let movie = movie.map_err(|err| io_error(path, err))?;
    if !movie.info().decodable {
        return Err(io_error(path, format_args!("{} pictures cannot be decoded", movie.info().codec_detail)));
    }
    Ok(movie)
}

fn io_error(path: &Path, err: impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use soundcraft_time::FrameRate;
    use soundcraft_video::isobmff::{CodecConfig, open};

    #[test]
    fn rendered_movie_keeps_a_fixed_canvas_for_two_original_picture_sizes() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-raster").unwrap());
        let mut engine = crate::Engine::default();
        engine.session_mut().frame_rate = FrameRate::Fps24;
        for (file, start, width, height) in [("Standard.mp4", 0, 4, 3), ("Wide.mp4", 8_000, 16, 9)] {
            let path = dir.0.join(file);
            // Original white source pictures at different aspect ratios.
            std::fs::write(&path, soundcraft_video::synth::h264_mp4_with(4, 1, width, height, 24, &|_, _, _| [235, 128, 128]).unwrap()).unwrap();
            engine.execute("file.import_video", &json!({"path":path,"at":start,"import_audio":false})).unwrap();
        }
        let sources = engine.session().videos.clone();
        assert!(engine.execute("video.picture_raster", &json!({"size":[319,180]})).is_err());
        let size = json!({"size":[320,180]});
        assert_eq!(engine.execute("video.picture_raster", &size).unwrap(), size);
        let output = dir.0.join("Fixed.mov");
        engine.execute(COMMAND, &json!({"path":output,"start":0,"end":16_000})).unwrap();
        let mut movie = Movie::open(std::fs::read(&output).unwrap()).unwrap();
        assert_eq!((movie.info().width, movie.info().height, movie.info().frame_count), (320, 180, 8));
        let standard = movie.frame(0).unwrap();
        let wide = movie.frame(7).unwrap();
        let luma = |frame: &Frame, x: usize| frame.rgba[(90 * 320 + x) * 4];
        assert!(luma(&standard, 5) < 20 && luma(&standard, 160) > 220);
        assert!(luma(&wide, 5) > 220 && luma(&wide, 160) > 220);
        assert_eq!(engine.session().videos, sources);

        let session = dir.0.join("Fixed.scraft");
        engine.execute("session.save_as", &json!({"path":session})).unwrap();
        let mut reopened = crate::Engine::default();
        crate::io::open_session(&mut reopened, &session).unwrap();
        assert_eq!(reopened.execute("video.picture_raster", &json!({})).unwrap(), size);
        assert_eq!(reopened.execute("video.picture_raster", &json!({"size":null})).unwrap()["size"], serde_json::Value::Null);
    }

    #[test]
    fn rec709_delivery_signals_and_converts_black_and_white_to_the_selected_range() {
        use soundcraft_video::isobmff::ColorInfo;

        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-color").unwrap());
        let input = dir.0.join("Color target.mp4");
        let original = soundcraft_video::synth::h264_mp4_with(4, 1, 10, 6, 24, &|_, x, _| match x {
            0..=2 => [16, 128, 128],
            3..=5 => [235, 128, 128],
            6..=7 => [81, 90, 240],
            _ => [41, 240, 110],
        })
        .unwrap();
        std::fs::write(&input, original).unwrap();
        let mut e = crate::Engine::default();
        e.session_mut().frame_rate = FrameRate::Fps24;
        e.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        for (space, full, black, white) in [("rec709_limited", false, 16_i16, 235_i16), ("rec709_full", true, 0, 255)] {
            let output = dir.0.join(format!("{space}.mov"));
            e.execute(COMMAND, &json!({"path":output,"picture_codec":"h264","color_space":space})).unwrap();
            let bytes = std::fs::read(output).unwrap();
            let index = open(&bytes).unwrap();
            let (track, picture) = index.tracks.iter().enumerate().find(|(_, t)| matches!(t.codec(), Some(CodecConfig::Avc(_)))).unwrap();
            assert_eq!(
                picture.entries[0].video.as_ref().unwrap().color,
                Some(ColorInfo::Nclx { primaries: 1, transfer: 1, matrix: 1, full_range: full })
            );
            let mut decoder = soundcraft_video::h264::Decoder::from_avcc(&picture.codec_params().extradata).unwrap();
            let first = index.read_sample(&bytes, track, 0).unwrap();
            let mut decoded = decoder.decode(&first, 0).unwrap();
            decoded.extend(decoder.flush());
            let frame = &decoded[0];
            assert_eq!((frame.color.primaries, frame.color.transfer, frame.color.matrix, frame.color.full_range), (1, 1, 1, full));
            let y = |x| i16::from(frame.y[30 * frame.y_stride + x]);
            assert!((y(20) - black).abs() <= 3);
            assert!((y(70) - white).abs() <= 3);
            assert!(y(115) > y(140));
        }
        let denied = dir.0.join("Unavailable.mov");
        let error = e.execute(COMMAND, &json!({"path":denied,"picture_codec":"h264","color_space":"rec2020_pq"})).unwrap_err();
        assert!(error.to_string().contains("video color space is unavailable"));
        assert!(!denied.exists());
        let error = e.execute(COMMAND, &json!({"path":denied,"color_space":"rec709_full"})).unwrap_err();
        assert!(error.to_string().contains("select rendered H.264"));
        assert!(!denied.exists());
    }

    #[test]
    fn h264_quality_and_bitrate_targets_preserve_frame_order_and_audio_sync() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-h264-delivery").unwrap());
        let input = dir.0.join("Frame numbers.mp4");
        let bytes = soundcraft_video::synth::h264_mp4_with(8, 2, 10, 6, 24, &|index, x, y| {
            let level =
                if x < 4 && y == 0 { if index & (1 << x) != 0 { 210 } else { 40 } } else { (67 + (x * 29 + y * 19 + index * 31) % 148) as u8 };
            [level, 128, 128]
        })
        .unwrap();
        std::fs::write(&input, bytes).unwrap();
        let mut e = crate::Engine::default();
        e.session_mut().frame_rate = FrameRate::Fps24;
        e.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        let mut streams = Vec::new();
        for (name, bitrate) in [("Quality", None), ("Target", Some(96))] {
            let path = dir.0.join(format!("{name}.mov"));
            let result = e.execute(COMMAND, &json!({"path":path,"picture_codec":"h264","picture_bitrate":bitrate})).unwrap();
            assert_eq!(result["picture_frames"], 8);
            assert_eq!(result["audio_samples"], 16_000);
            let bytes = std::fs::read(path).unwrap();
            let index = open(&bytes).unwrap();
            let (track, picture) = index.tracks.iter().enumerate().find(|(_, track)| matches!(track.codec(), Some(CodecConfig::Avc(_)))).unwrap();
            assert_eq!(picture.tkhd_duration, 16_000);
            streams.push(index.read_sample(&bytes, track, 0).unwrap());
            let mut movie = Movie::open(bytes).unwrap();
            for expected in 0..8 {
                let frame = movie.frame_at((expected as f64 + 0.25) / 24.0).unwrap();
                let number = (0..4).fold(0, |number, x| {
                    let value = frame.rgba[((7 * frame.width as usize) + x * 16 + 7) * 4];
                    number | (usize::from(value > 128) << x)
                });
                assert_eq!(number, expected);
            }
        }
        assert_ne!(streams[0], streams[1]);
    }

    #[test]
    fn burn_timecode_draws_the_start_and_last_labels_only_into_enabled_picture() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-burn-timecode").unwrap());
        let input = dir.0.join("Reference.mp4");
        let picture = soundcraft_video::synth::h264_mp4_with(12, 2, 10, 6, 24, &|_, _, _| [90, 128, 128]).unwrap();
        std::fs::write(&input, picture).unwrap();
        let mut e = crate::Engine::default();
        let s = e.session_mut();
        s.frame_rate = FrameRate::Fps24;
        s.timecode_start = s.sample_rate.samples(3600.0);
        e.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        let invalid = dir.0.join("Conflict.mov");
        assert!(e.execute(COMMAND, &json!({"path":invalid,"source_picture":true,"burn_timecode":true})).is_err());
        assert!(!invalid.exists());
        for enabled in [false, true] {
            let out = dir.0.join(format!("burn-{enabled}.mov"));
            let result = e.execute(COMMAND, &json!({"path":out,"start":4000,"end":12000,"burn_timecode":enabled,"timecode":false})).unwrap();
            assert_eq!(result["picture_frames"], 4);
            assert!(result["first_timecode_frame"].is_null());
            let mut movie = Movie::open(std::fs::read(out).unwrap()).unwrap();
            for (i, label) in [(0, "01:00:00:02"), (3, "01:00:00:05")] {
                let frame = movie.frame_at(i as f64 / 24.0).unwrap();
                let mut expected = vec![0; frame.rgba.len()];
                if enabled {
                    burn_timecode::draw(&mut expected, (frame.width, frame.height), label);
                }
                let bright = |pixel: &[u8]| pixel[..3].iter().all(|v| *v >= 192);
                assert!(
                    frame.rgba.chunks_exact(4).zip(expected.chunks_exact(4)).all(|(actual, expected)| bright(actual) == bright(expected)),
                    "enabled {enabled}, frame {i}, label {label}"
                );
            }
        }
    }

    #[test]
    fn source_picture_preserves_compressed_packets_and_rejects_a_trimmed_range() {
        use soundcraft_video::isobmff::TrackKind as StreamKind;
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-source-picture").unwrap());
        let input = dir.0.join("Source.mp4");
        let output = dir.0.join("Delivery.mov");
        let original = soundcraft_video::synth::h264_mp4_with(8, 2, 32, 18, 24, &|i, _, _| soundcraft_video::synth::frame_color(i)).unwrap();
        std::fs::write(&input, &original).unwrap();
        let mut engine = crate::Engine::default();
        engine.session_mut().frame_rate = FrameRate::Fps24;
        engine.execute("file.import_video", &json!({"path":input, "import_audio":false})).unwrap();
        let result = engine.execute(COMMAND, &json!({"path":output,"source_picture":true})).unwrap();
        assert_eq!(result["audio_samples"], 16_000);
        assert_eq!(result["picture_frames"], 8);
        let delivery = std::fs::read(&output).unwrap();
        fn packets(bytes: &[u8]) -> Vec<Vec<u8>> {
            let index = open(bytes).unwrap();
            let (track, picture) = index.tracks.iter().enumerate().find(|(_, track)| track.kind == StreamKind::Video).unwrap();
            (0..picture.samples.len()).map(|i| index.read_sample(&bytes, track, i).unwrap()).collect()
        }
        assert_eq!(packets(&original), packets(&delivery));
        let trimmed = dir.0.join("Trimmed.mov");
        let error = engine.execute(COMMAND, &json!({"path":trimmed,"source_picture":true,"start":2000,"end":16000})).unwrap_err();
        assert!(error.to_string().contains("one untrimmed clip"));
        assert!(!trimmed.exists());
    }

    #[test]
    fn pcm_and_aac_deliver_the_same_picture_and_exact_audio_range() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-audio-codec").unwrap());
        let input = dir.0.join("Source.mov");
        std::fs::write(&input, soundcraft_video::synth::mjpeg_pcm_mov(8).unwrap()).unwrap();
        let mut e = crate::Engine::default();
        e.session_mut().frame_rate = FrameRate::Fps24;
        e.execute("file.import_video", &json!({"path":input})).unwrap();
        let mut deliveries = Vec::new();
        for codec in ["pcm", "aac"] {
            let file = dir.0.join(format!("{codec}.mov"));
            let delivery = e.execute(COMMAND, &json!({"path":file,"timecode":false,"start":4_000,"end":16_000,"audio":codec})).unwrap();
            assert_eq!(delivery["audio"], codec);
            assert_eq!(delivery["audio_samples"], 12_000);
            assert_eq!(delivery["picture_frames"], 6);
            let bytes = std::fs::read(file).unwrap();
            let index = open(&bytes).unwrap();
            let (picture, track) =
                index.tracks.iter().enumerate().find(|(_, track)| track.kind == soundcraft_video::isobmff::TrackKind::Video).unwrap();
            deliveries.push((0..track.samples.len()).map(|i| index.read_sample(&bytes, picture, i).unwrap()).collect::<Vec<_>>());
            let (info, data) = craft_audio::decode(&bytes, Some("mov")).unwrap();
            let expected = if codec == "pcm" { craft_audio::CodecId::Pcm } else { craft_audio::CodecId::Aac };
            assert_eq!(info.codec, expected);
            assert_eq!(data.frames(), 12_000);
            assert!(data.peak() > 0.05);
        }
        assert_eq!(deliveries[0], deliveries[1]);
    }

    #[test]
    fn movie_delivery_uses_the_nonzero_session_timecode_and_exact_selection() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-delivery").unwrap());
        let input = dir.0.join("Source.mp4");
        let output = dir.0.join("Delivery.mov");
        std::fs::write(&input, soundcraft_video::synth::h264_mp4(12, 2).unwrap()).unwrap();
        let mut e = crate::Engine::default();
        let s = e.session_mut();
        s.frame_rate = FrameRate::Fps24;
        s.timecode_start = s.sample_rate.samples(3600.0);
        e.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        let params = json!({"path":output,"start":6_000,"end":18_000});
        let result = e.execute(COMMAND, &params).unwrap();
        assert_eq!(result["picture_frames"], 6);
        assert_eq!(result["audio_samples"], 12_000);
        assert_eq!(result["first_timecode_frame"], 86_403);
        let bytes = std::fs::read(&output).unwrap();
        let index = open(&bytes).unwrap();
        let timecode = index
            .tracks
            .iter()
            .find_map(|track| match track.codec() {
                Some(CodecConfig::Timecode(tc)) => Some(tc),
                _ => None,
            })
            .unwrap();
        assert_eq!((timecode.timescale, timecode.frame_duration, timecode.start_frame), (24, 1, Some(86_403)));
        assert!(e.execute(COMMAND, &params).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), bytes);
        let movie = Movie::open(bytes).unwrap();
        assert!((movie.info().duration - 0.25).abs() < 1e-9);
        assert_eq!(movie.info().frame_count, 6);

        let cancelled = dir.0.join("Cancelled.mov");
        let mut job = crate::cmd::movie_bounce_job(&e, &json!({"path":cancelled,"start":6_000,"end":18_000})).unwrap();
        assert!(job.step(|| false).unwrap().is_none());
        drop(job);
        assert!(!cancelled.exists());
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2);
    }
    #[test]
    fn audio_only_mov_uses_the_requested_mix_and_keeps_exact_sample_bounds() {
        use soundcraft_model::{Clip, FileFormat, Route};

        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-audio-only-mov").unwrap());
        let mut e = crate::Engine::default();
        let s = e.session_mut();
        let bus = s.add_bus("Delivery", ChannelFormat::Mono);
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
        let samples = (0..12_000).map(|i| (i as f32 * 0.08).sin() * 0.3).collect();
        let tone = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
        let source = super::super::add_source(s, "Tone", tone, None, FileFormat::Wav);
        let clip = s.new_clip_id();
        crate::edit::place_clip(s, track, Clip::audio(clip, "Tone", source, 0, 0, 12_000));
        s.track_mut(track).unwrap().mixer.output = Route::Bus(bus);

        for codec in ["pcm", "aac"] {
            let path = dir.0.join(format!("{codec}.mov"));
            let delivery =
                e.execute(COMMAND, &json!({"path":path,"picture":false,"source":"Delivery","start":37,"end":10_041,"audio":codec})).unwrap();
            assert_eq!(delivery["range"], json!({"start":37,"end":10_041}));
            assert_eq!(delivery["audio_samples"], 10_004);
            assert_eq!(delivery["picture_frames"], 0);
            assert!(delivery["first_timecode_frame"].is_null());
            let bytes = std::fs::read(path).unwrap();
            let index = open(&bytes).unwrap();
            assert_eq!(index.tracks.len(), 1);
            assert_eq!(index.tracks[0].kind, soundcraft_video::isobmff::TrackKind::Audio);
            let (_, data) = craft_audio::decode(&bytes, Some("mov")).unwrap();
            assert_eq!(data.frames(), 10_004);
            assert!(data.peak() > 0.15);
        }
    }

    #[test]
    fn ordered_movie_mixes_have_independent_content_and_the_same_picture_duration() {
        use soundcraft_model::{Clip, FileFormat, Route};
        use soundcraft_video::isobmff::TrackKind as StreamKind;

        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-ordered-movie").unwrap());
        let input = dir.0.join("Original.mp4");
        std::fs::write(&input, soundcraft_video::synth::h264_mp4(18, 2).unwrap()).unwrap();
        let mut e = crate::Engine::default();
        let s = e.session_mut();
        s.frame_rate = FrameRate::Fps24;
        s.timecode_start = s.sample_rate.samples(3600.0);
        e.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        let s = e.session_mut();
        for (name, level, format) in [("Program", 0.45, ChannelFormat::Stereo), ("Dialogue", 0.2, ChannelFormat::Mono)] {
            let bus = s.add_bus(name, format);
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            let tone = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 24_000]] };
            let source = super::super::add_source(s, name, tone, None, FileFormat::Wav);
            let clip = s.new_clip_id();
            crate::edit::place_clip(s, track, Clip::audio(clip, name, source, 0, 0, 24_000));
            s.track_mut(track).unwrap().mixer.output = Route::Bus(bus);
        }

        for codec in ["pcm", "aac"] {
            let path = dir.0.join(format!("{codec}.mov"));
            let result = e.execute(COMMAND, &json!({"path":path,"audio":codec,"sources":["Dialogue","Program"],"start":6_000,"end":18_000})).unwrap();
            assert_eq!(result["audio_streams"], 2);
            assert_eq!(result["first_timecode_frame"], 86_403);
            let bytes = std::fs::read(&path).unwrap();
            let index = open(&bytes).unwrap();
            let streams: Vec<_> = index.tracks.iter().enumerate().filter(|(_, track)| track.kind == StreamKind::Audio).collect();
            let picture = index.tracks.iter().find(|track| track.kind == StreamKind::Video).unwrap();
            assert_eq!(picture.tkhd_duration, 12_000);
            assert_eq!(streams.iter().map(|(_, track)| track.handler_name.as_str()).collect::<Vec<_>>(), ["Dialogue", "Program"]);
            assert!(streams.iter().all(|(_, track)| track.tkhd_duration == picture.tkhd_duration));
            let timecode = index
                .tracks
                .iter()
                .find_map(|track| match track.codec() {
                    Some(CodecConfig::Timecode(tc)) => Some(tc),
                    _ => None,
                })
                .unwrap();
            assert_eq!(timecode.start_frame, Some(86_403));
            let [mono, stereo] = streams.as_slice() else { panic!("expected two audio streams") };
            let (mono_sample, stereo_sample) = (
                index.read_sample(&bytes, mono.0, mono.1.samples.len() / 2).unwrap(),
                index.read_sample(&bytes, stereo.0, stereo.1.samples.len() / 2).unwrap(),
            );
            assert_ne!(mono_sample, stereo_sample);
            if codec == "pcm" {
                assert_eq!(stereo_sample.len(), 2 * mono_sample.len());
                assert!(i16::from_le_bytes([mono_sample[0], mono_sample[1]]) > 0);
                assert!(i16::from_le_bytes([stereo_sample[0], stereo_sample[1]]) > 0);
            }
        }
        let invalid = dir.0.join("Invalid.mov");
        assert!(e.execute(COMMAND, &json!({"path":invalid,"sources":["Dialogue","Missing"]})).is_err());
        assert!(!invalid.exists());
    }
}
