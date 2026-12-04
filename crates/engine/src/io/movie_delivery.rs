//! Render the selected picture and main mix into a QuickTime delivery file.

use super::{BOUNCE_BLOCK_FRAMES, BounceFoldDown, BounceSpan, MAX_BOUNCE_SECS, MoviePart, Out, bounce_layout, fill};
use crate::{EngineError, Result, file_access};
use soundcraft_model::{ChannelFormat, ClipContent, Session, SourceId, TrackId, TrackKind, VideoSource};
use soundcraft_time::{Range, Samples};
use soundcraft_video::isobmff::{Brand, Mp4Writer, PcmConfig, SampleEntry, TimecodeConfig, TrackConfig, WriteSample, WriterOptions};
use soundcraft_video::{Frame, Movie, convert::scale_rgba, fit_size, mjpeg};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const COMMAND: &str = "file.bounce_movie";
static NEXT_PART: AtomicU64 = AtomicU64::new(0);

fn bad(why: &str) -> EngineError {
    crate::cmd::bad(COMMAND, why)
}

/// Finished picture and main-mix delivery.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct DeliveredMovie {
    pub bytes: u64,
    pub picture_frames: i64,
    pub audio_samples: Samples,
    pub range: Range,
    pub first_timecode_frame: Option<u32>,
}

/// A cancellable movie render. Each step writes at most a picture or an audio block at a time.
pub struct MovieBounce {
    session: Arc<Session>,
    path: PathBuf,
    mux: Option<Mp4Writer<Out>>,
    part: MoviePart,
    replace: bool,
    picture_track: TrackId,
    picture: usize,
    audio: usize,
    range: Range,
    first: i64,
    next: i64,
    end: i64,
    first_timecode_frame: Option<u32>,
    picture_duration: u32,
    raster: (u32, u32),
    rgba: Vec<u8>,
    encoder: mjpeg::Encoder,
    movie: Option<(SourceId, Movie)>,
    mix: soundcraft_mix::RangeRender,
    fold: Option<ChannelFormat>,
    block: Vec<Vec<f32>>,
    audio_done: Samples,
}

impl MovieBounce {
    /// Render the chosen main picture track and main mix. Without an explicit main picture track,
    /// a video track with picture in the requested range is chosen in timeline order.
    pub fn new(session: Arc<Session>, path: &Path, requested: Range, timecode: bool, replace: bool) -> Result<Self> {
        if !path.extension().and_then(|s| s.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("mov")) {
            return Err(bad("the movie filename must end in .mov"));
        }
        let overlaps = |clip: &soundcraft_model::Clip| clip.is_video() && !clip.muted && (requested.is_empty() || clip.range().overlaps(&requested));
        let main = crate::cmd::main_video_track(&session);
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
        let movie = open_picture(source)?;
        let info = movie.info();
        let raster = fit_size(display_width(info.width, info.pixel_aspect), info.height, 1920, 1080);
        let requested = if requested.is_empty() {
            let end = track.clips().iter().filter(|clip| overlaps(clip)).map(soundcraft_model::Clip::end).max().unwrap_or(first_clip.end());
            Range::new(first_clip.start, end)
        } else {
            requested
        };
        let range = BounceSpan::new(requested, &session, true).delivery;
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
        let first_timecode_frame = if timecode {
            Some(i32::try_from(first).ok().filter(|&frame| frame >= 0).ok_or_else(|| bad("the first timecode frame is outside the MOV range"))? as u32)
        } else {
            None
        };

        file_access::check_write(path).map_err(EngineError::Io)?;
        let destination = super::file_key(path);
        if session.videos.iter().any(|source| super::file_key(Path::new(&source.path)) == destination) {
            return Err(bad("choose a destination separate from the session's picture sources"));
        }
        let id = NEXT_PART.fetch_add(1, Ordering::Relaxed);
        let part_path = path.with_file_name(format!(".soundcraft-movie-{}-{id}.part", std::process::id()));
        file_access::check_write(&part_path).map_err(EngineError::Io)?;
        let out = Out::create(&part_path).map_err(|err| io_error(path, err))?;
        let part = MoviePart(part_path);
        let mut options = WriterOptions::new(Brand::Mov);
        options.movie_timescale = sr.hz();
        let mut mux = Mp4Writer::new(out, options).map_err(|err| io_error(path, err))?;
        let picture =
            mux.add_track(TrackConfig::new(SampleEntry::jpeg(raster.0 as u16, raster.1 as u16), timescale)).map_err(|err| io_error(path, err))?;
        if let Some(start_frame) = first_timecode_frame {
            let tmcd = TimecodeConfig {
                flags: u32::from(rate.is_drop()),
                timescale,
                frame_duration: picture_duration,
                frames_per_second: rate.nominal() as u8,
                ..TimecodeConfig::default()
            };
            mux.add_timecode_track(picture, tmcd, start_frame).map_err(|err| io_error(path, err))?;
        }
        let (_, channels, fold, _) = bounce_layout(&session, None, BounceFoldDown::Stereo);
        let pcm = PcmConfig { bits: 16, float: false, big_endian: false, signed: true, channels: channels as u32, sample_rate: sr.as_f64() };
        let audio = mux.add_track(TrackConfig::new(SampleEntry::pcm(pcm), sr.hz())).map_err(|err| io_error(path, err))?;
        let mix = soundcraft_mix::RangeRender::new(&session, None, range, BOUNCE_BLOCK_FRAMES);
        Ok(Self {
            session,
            path: path.to_path_buf(),
            part,
            replace,
            mux: Some(mux),
            picture_track,
            picture,
            audio,
            range,
            first,
            next: first,
            end,
            first_timecode_frame,
            picture_duration,
            raster,
            rgba: vec![0; raster.0 as usize * raster.1 as usize * 4],
            encoder: mjpeg::Encoder::default(),
            movie: Some((source_id, movie)),
            mix,
            fold,
            block: vec![Vec::new(); channels],
            audio_done: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn range(&self) -> Range {
        self.range
    }

    pub fn progress(&self) -> f32 {
        let picture = (self.next - self.first) as f32 / (self.end - self.first).max(1) as f32;
        let audio = self.audio_done as f32 / self.range.len().max(1) as f32;
        (picture + audio) * 0.5
    }

    pub fn step(&mut self, mut more: impl FnMut() -> bool) -> Result<Option<DeliveredMovie>> {
        loop {
            let video_at = self.session.frame_rate.samples_at_frame(self.next, self.session.sample_rate).saturating_sub(self.session.timecode_start);
            if self.audio_done < self.range.len() && (self.next >= self.end || self.range.start + self.audio_done <= video_at) {
                self.write_audio()?;
            } else if self.next < self.end {
                self.write_picture(video_at)?;
                self.next += 1;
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

    fn frame_at(&mut self, at: Samples) -> Result<Option<(Arc<Frame>, f64)>> {
        let Some((source, secs)) = self.session.track(self.picture_track).and_then(|track| {
            track.clips().iter().find_map(|clip| {
                if !clip.muted
                    && clip.range().contains(at)
                    && let ClipContent::Video { source, offset } = clip.content
                {
                    Some((source, self.session.sample_rate.seconds(at.saturating_sub(clip.start).saturating_add(offset))))
                } else {
                    None
                }
            })
        }) else {
            return Ok(None);
        };
        if self.movie.as_ref().is_none_or(|(id, _)| *id != source) {
            let source = self.session.video(source).ok_or_else(|| bad("picture source is unavailable"))?;
            self.movie = Some((source.id, open_picture(source)?));
        }
        let (_, movie) = self.movie.as_mut().ok_or_else(|| bad("picture source is unavailable"))?;
        let aspect = movie.info().pixel_aspect;
        Ok(Some((movie.frame_at(secs).map_err(|err| io_error(&self.path, err))?, aspect)))
    }

    fn write_picture(&mut self, at: Samples) -> Result<()> {
        let (width, height) = self.raster;
        let frame = self.frame_at(at)?;
        if let Some((frame, aspect)) = &frame
            && frame.width == width
            && frame.height == height
            && *aspect == 1.0
        {
            let packet = self.encoder.encode(width, height, 4, &frame.rgba).map_err(|err| io_error(&self.path, err))?;
            return self.write_sample(self.picture, &packet, self.picture_duration);
        }
        self.rgba.fill(0);
        if let Some((frame, aspect)) = frame {
            let (w, h) = fit_size(display_width(frame.width, aspect), frame.height, width, height);
            let (w, h) = (w as usize, h as usize);
            let stride = width as usize * 4;
            let left = (width as usize - w) / 2 * 4;
            let top = (height as usize - h) / 2;
            let pixels = scale_rgba(&frame.rgba, frame.width as usize, frame.height as usize, w, h);
            for (src, dst) in pixels.chunks_exact(w * 4).zip(self.rgba.chunks_exact_mut(stride).skip(top)) {
                dst[left..left + w * 4].copy_from_slice(src);
            }
        }
        let packet = self.encoder.encode(width, height, 4, &self.rgba).map_err(|err| io_error(&self.path, err))?;
        self.write_sample(self.picture, &packet, self.picture_duration)
    }

    fn write_audio(&mut self) -> Result<()> {
        let (chunk, frames) = self.mix.next_block(&self.session).ok_or_else(|| bad("the main mix ended before the picture"))?;
        fill(&mut self.block, chunk, frames, self.fold, false, 1.0);
        let mut pcm = Vec::with_capacity(frames * self.block.len() * 2);
        for i in 0..frames {
            for channel in &self.block {
                let value = (channel[i] * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
                pcm.extend_from_slice(&value.to_le_bytes());
            }
        }
        self.write_sample(self.audio, &pcm, frames as u32)?;
        self.audio_done += frames as Samples;
        Ok(())
    }

    fn write_sample(&mut self, track: usize, data: &[u8], duration: u32) -> Result<()> {
        self.mux
            .as_mut()
            .ok_or_else(|| bad("movie has already finished"))?
            .write_sample(track, WriteSample { data, duration, composition_offset: 0, is_sync: true })
            .map_err(|err| io_error(&self.path, err))
    }

    fn finish(&mut self) -> Result<DeliveredMovie> {
        let mux = self.mux.take().ok_or_else(|| bad("movie has already finished"))?;
        let output = mux.finish().map_err(|err| io_error(&self.path, err))?;
        let bytes = if self.replace { output.complete(&self.part.0, &self.path)? } else { output.complete_new(&self.part.0, &self.path)? };
        Ok(DeliveredMovie {
            bytes,
            picture_frames: self.end - self.first,
            audio_samples: self.audio_done,
            range: self.range,
            first_timecode_frame: self.first_timecode_frame,
        })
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
}
