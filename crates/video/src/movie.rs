//! [`Movie`]: index a movie and decode frames at times to RGBA.

use crate::convert::{Matrix, PlaneConverter, Planes, planar_to_rgba_at_step, scale_rgba};
use crate::isobmff::{self, ByteSource, CodecConfig, Mp4File, TrackKind};
use crate::{Result, VideoError};
use craft_media::mxf;
use craft_video::dnx;
use craft_video::hevc::decode as hevc;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::Arc;

/// A random-access byte source a [`Movie`] can read from (in-memory bytes, or a file on native).
pub type SharedSource = Arc<dyn ByteSource + Send + Sync>;

/// Largest picture we decode (bounds every allocation derived from the file).
pub(crate) const MAX_PIXELS: u64 = 8192 * 8192;

/// Output resolution of the desktop preview. Decoding uses the same source frame in both modes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewQuality {
    #[default]
    Full,
    Draft,
}

impl PreviewQuality {
    fn step(self) -> usize {
        match self {
            Self::Full => 1,
            Self::Draft => 2,
        }
    }

    fn raster(self, width: u32, height: u32) -> (u32, u32) {
        let step = self.step() as u32;
        (width.div_ceil(step), height.div_ceil(step))
    }
}

/// A decoded picture, packed RGBA (8 bits per channel, `width * height * 4` bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Presentation index (0-based, in display order).
    pub index: usize,
    /// Presentation time in seconds from the start of the movie.
    pub time: f64,
}

impl Frame {
    /// Downscaled copy that fits inside `max_w` × `max_h` (aspect kept; never upscales).
    pub fn fit(&self, max_w: u32, max_h: u32) -> Frame {
        let (w, h) = fit_size(self.width, self.height, max_w, max_h);
        if (w, h) == (self.width, self.height) {
            return self.clone();
        }
        Frame {
            width: w,
            height: h,
            rgba: scale_rgba(&self.rgba, self.width as usize, self.height as usize, w as usize, h as usize),
            index: self.index,
            time: self.time,
        }
    }

    /// Fit this frame into a square-pixel output, with opaque black bars as needed.
    pub fn letterbox_into(&self, pixel_aspect: f64, raster: (u32, u32), upscale: bool, dst: &mut [u8]) -> Result<()> {
        let (width, height) = raster;
        let rgba_len = |w: u32, h: u32| (w as usize).checked_mul(h as usize)?.checked_mul(4);
        if self.width == 0
            || self.height == 0
            || width == 0
            || height == 0
            || rgba_len(self.width, self.height) != Some(self.rgba.len())
            || rgba_len(width, height) != Some(dst.len())
        {
            return Err(VideoError::Decode("wrong buffer size for the picture raster".into()));
        }
        let display_width = (f64::from(self.width) * pixel_aspect).round().max(1.0) as u32;
        let (scaled_width, scaled_height) = if upscale {
            let scale = (f64::from(width) / f64::from(display_width)).min(f64::from(height) / f64::from(self.height));
            let w = (f64::from(display_width) * scale).round() as u32;
            let h = (f64::from(self.height) * scale).round() as u32;
            (w.clamp(1, width), h.clamp(1, height))
        } else {
            fit_size(display_width, self.height, width, height)
        };
        if (scaled_width, scaled_height) != raster {
            for pixel in dst.chunks_exact_mut(4) {
                pixel.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let (w, h) = (scaled_width as usize, scaled_height as usize);
        let stride = width as usize * 4;
        let left = (width as usize - w) / 2 * 4;
        let top = (height as usize - h) / 2;
        let pixels = scale_rgba(&self.rgba, self.width as usize, self.height as usize, w, h);
        for (src, dst) in pixels.chunks_exact(w * 4).zip(dst.chunks_exact_mut(stride).skip(top)) {
            dst[left..left + w * 4].copy_from_slice(src);
        }
        Ok(())
    }
}

/// The size that fits `w` × `h` inside `max_w` × `max_h`, keeping the aspect ratio (≥ 1 px).
pub fn fit_size(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (1, 1);
    }
    let s = (f64::from(max_w.max(1)) / f64::from(w)).min(f64::from(max_h.max(1)) / f64::from(h)).min(1.0);
    (((f64::from(w) * s).round() as u32).max(1), ((f64::from(h) * s).round() as u32).max(1))
}

/// What the movie's picture is, and whether we can decode it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MovieInfo {
    /// Coded picture size (after cropping), in pixels.
    pub width: u32,
    pub height: u32,
    /// Pixel aspect ratio (1.0 = square pixels).
    pub pixel_aspect: f64,
    /// Length of the picture track in seconds.
    pub duration: f64,
    /// Nominal frame rate (frames per second).
    pub frame_rate: f64,
    pub frame_count: usize,
    /// Short codec id: `h264`, `prores`, `mjpeg`, `hevc`, …
    pub codec: String,
    /// Human-readable codec description (e.g. "H.264 High", "Apple ProRes 422 HQ").
    pub codec_detail: String,
    /// True when SoundCraft can decode this picture (otherwise frame requests return `Err`).
    pub decodable: bool,
    /// The file also has an audio track.
    pub has_audio: bool,
    /// QuickTime (`.mov`) rather than ISO MP4 brand.
    pub quicktime: bool,
}

impl MovieInfo {
    /// Display aspect ratio (width / height, including pixel aspect).
    pub fn display_aspect(&self) -> f64 {
        if self.height == 0 { 16.0 / 9.0 } else { f64::from(self.width) * self.pixel_aspect / f64::from(self.height) }
    }
}

/// The movie's presentation index, shared by the decoder and playback diagnostics.
#[derive(Clone)]
pub struct FrameSchedule {
    times: Arc<[f64]>,
    duration: f64,
}

impl FrameSchedule {
    /// The frame that should be visible at this time.
    pub fn frame_at(&self, secs: f64) -> Option<usize> {
        if !secs.is_finite() || secs < 0.0 || secs >= self.duration {
            return None;
        }
        // Allow for rounding of times computed from sample positions.
        Some(self.times.partition_point(|&t| t <= secs + 1e-7).saturating_sub(1))
    }

    /// The number of pictures whose display intervals have ended at this time.
    pub fn expired_at(&self, secs: f64) -> usize {
        self.frame_at(secs).unwrap_or_else(|| if secs >= self.duration { self.times.len() } else { 0 })
    }

    /// The closest display interval boundary, including the beginning and end of the movie.
    pub fn nearest_boundary(&self, secs: f64) -> f64 {
        let secs = secs.clamp(0.0, self.duration);
        let next = self.times.partition_point(|&time| time < secs);
        let before = next.checked_sub(1).and_then(|i| self.times.get(i)).copied().unwrap_or(0.0).max(0.0);
        let after = self.times.get(next).copied().unwrap_or(self.duration).min(self.duration);
        if secs - before < after - secs { before } else { after }
    }
}

enum Codec {
    H264 { avcc: Vec<u8> },
    Hevc { hvcc: Vec<u8> },
    Dnx { cid: u32 },
    ProRes,
    Jpeg,
    Unsupported(String),
}

fn probe_dnx(src: &dyn ByteSource, sample: Option<&isobmff::Sample>) -> Result<dnx::FrameHeader> {
    let sample = sample.ok_or(VideoError::NoVideoTrack)?;
    // Only the bounded coding-unit header is needed to distinguish DNxHD from DNxHR.
    let mut prefix = vec![0; (sample.size as usize).min(64 * 1024)];
    src.read_at(sample.offset, &mut prefix).map_err(|error| VideoError::Container(error.to_string()))?;
    dnx::probe(&prefix).map_err(|error| VideoError::Unsupported(error.to_string()))
}

fn dnx_dimensions(header: &dnx::FrameHeader) -> (u32, u32) {
    let fields = if header.interlaced && !header.frame_encoding { 2 } else { 1 };
    (header.width, header.lines * fields)
}

fn supported_dnx_picture(header: &dnx::FrameHeader) -> Result<()> {
    if header.chroma != dnx::ChromaFormat::Yuv422
        || header.alpha
        || !matches!(header.color_volume, dnx::ColorVolume::Bt709 | dnx::ColorVolume::Bt2020Ncl)
    {
        return Err(VideoError::Unsupported(format!(
            "{} preview requires 4:2:2 Y′CbCr without alpha, with BT.709 or BT.2020 non-constant luminance",
            dnx::cid_name(header.cid)
        )));
    }
    Ok(())
}

enum InterDecoder {
    H264(Box<crate::h264::Decoder>),
    Hevc(Box<hevc::Decoder>),
}

enum InterPicture {
    H264(crate::h264::Picture),
    Hevc(hevc::Picture),
}

impl InterPicture {
    fn pts(&self) -> i64 {
        match self {
            Self::H264(picture) => picture.pts,
            Self::Hevc(picture) => picture.pts,
        }
    }
}

impl InterDecoder {
    fn decode(&mut self, data: &[u8], pts: i64) -> Result<Vec<InterPicture>> {
        match self {
            Self::H264(decoder) => decoder
                .decode(data, pts)
                .map(|pictures| pictures.into_iter().map(InterPicture::H264).collect())
                .map_err(|error| VideoError::Decode(error.to_string())),
            Self::Hevc(decoder) => {
                decoder.decode(data, pts).map(|pictures| pictures.into_iter().map(InterPicture::Hevc).collect()).map_err(hevc_error)
            }
        }
    }

    fn flush(&mut self) -> Result<Vec<InterPicture>> {
        match self {
            Self::H264(decoder) => Ok(decoder.flush().into_iter().map(InterPicture::H264).collect()),
            Self::Hevc(decoder) => {
                let pictures = decoder.flush();
                if let Some(error) = decoder.take_error() {
                    return Err(hevc_error(error));
                }
                Ok(pictures.into_iter().map(InterPicture::Hevc).collect())
            }
        }
    }
}

fn hevc_error(error: hevc::Error) -> VideoError {
    match error {
        hevc::Error::Unsupported(reason) => VideoError::Unsupported(format!("HEVC: {reason}")),
        error => VideoError::Decode(format!("HEVC: {error}")),
    }
}

struct InterState {
    dec: InterDecoder,
    /// Next sample (decode order) to feed.
    next: usize,
    /// Last presentation index output, if any.
    last_out: Option<usize>,
    /// Output pictures not requested yet (presentation index → picture).
    ready: std::collections::BTreeMap<usize, InterPicture>,
}

/// A tiny LRU of decoded frames.
struct Lru<K: PartialEq + Copy> {
    cap: usize,
    items: VecDeque<(K, Arc<Frame>)>,
}

impl<K: PartialEq + Copy> Lru<K> {
    fn new(cap: usize) -> Self {
        Lru { cap: cap.max(1), items: VecDeque::new() }
    }
    fn get(&mut self, k: K) -> Option<Arc<Frame>> {
        let i = self.items.iter().position(|(x, _)| *x == k)?;
        let item = self.items.remove(i)?;
        let f = Arc::clone(&item.1);
        self.items.push_back(item);
        Some(f)
    }
    fn put(&mut self, k: K, f: Arc<Frame>) {
        self.items.retain(|(x, _)| *x != k);
        self.items.push_back((k, f));
        while self.items.len() > self.cap {
            self.items.pop_front();
        }
    }
    fn contains(&self, k: K) -> bool {
        self.items.iter().any(|(x, _)| *x == k)
    }
}

/// An opened movie: container index plus decoder state and frame caches.
pub struct Movie {
    src: SharedSource,
    container: Container,
    track: usize,
    info: MovieInfo,
    nominal_frame_rate: Option<(u32, u32)>,
    codec: Codec,
    /// Presentation index → sample index (decode order).
    order: Vec<usize>,
    /// Sample index → presentation index.
    rank: Vec<usize>,
    schedule: FrameSchedule,
    inter: Option<InterState>,
    preview_converter: Option<Arc<dyn PlaneConverter>>,
    cache: Lru<(usize, PreviewQuality)>,
    thumbs: Lru<(usize, u32)>,
    /// Decoded frames since open (statistics for tests and the UI).
    pub decoded: u64,
}

enum Container {
    Iso(Mp4File),
    Op1a(mxf::MxfFile),
}

impl Container {
    fn size(&self, track: usize, sample: usize) -> u32 {
        match self {
            Self::Iso(file) => file.tracks.get(track).and_then(|track| track.samples.get(sample)).map_or(0, |sample| sample.size),
            Self::Op1a(file) => file.tracks.get(track).and_then(|track| track.samples.get(sample)).map_or(0, |sample| sample.size),
        }
    }

    fn sync_before(&self, track: usize, sample: usize) -> usize {
        match self {
            Self::Iso(file) => file.tracks.get(track).map_or(0, |track| track.sync_sample_before(sample)),
            Self::Op1a(file) => file.tracks.get(track).map_or(0, |track| track.sync_before(sample)),
        }
    }

    fn read(&self, source: &dyn ByteSource, track: usize, sample: usize) -> Result<Vec<u8>> {
        match self {
            Self::Iso(file) => file.read_sample(source, track, sample).map_err(|error| VideoError::Container(error.to_string())),
            Self::Op1a(file) => file.read_sample(source, track, sample).map_err(|error| VideoError::Container(error.to_string())),
        }
    }
}

impl std::fmt::Debug for Movie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Movie").field("info", &self.info).finish_non_exhaustive()
    }
}

impl Movie {
    /// Absolute source timecode at movie position zero. The frame number is continuous even
    /// for drop-frame numbering. The ratio gives the real duration of one frame in seconds.
    pub fn start_timecode(&self) -> Result<(i64, isobmff::TimecodeConfig)> {
        let Container::Iso(mp4) = &self.container else {
            return Err(VideoError::Unsupported("placement by embedded MXF timecode is unavailable".into()));
        };
        let video = &mp4.tracks[self.track];
        let linked = video.references.iter().filter(|(kind, _)| kind == b"tmcd").flat_map(|(_, ids)| ids);
        let linked: Vec<_> = linked.collect();
        let mut candidates = mp4
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.kind == TrackKind::Timecode && (linked.is_empty() || linked.contains(&&track.id)));
        let Some((index, track)) = candidates.next() else {
            return Err(VideoError::Unsupported("the picture has no embedded timecode track".into()));
        };
        if candidates.next().is_some() {
            return Err(VideoError::Unsupported("more than one timecode track applies to the picture".into()));
        }
        let unsupported = || VideoError::Unsupported("the timecode track has no supported frame value at the start of the movie".into());
        const NORMAL_RATE: i32 = 1 << 16;
        if track.timescale == 0 || !matches!(track.edits.as_slice(), [] | [isobmff::Edit { media_time: 0.., media_rate: NORMAL_RATE, .. }]) {
            return Err(unsupported());
        }
        let sample_index = track.sample_at_presentation_time(0).ok_or_else(unsupported)?;
        let sample = &track.samples[sample_index];
        let elapsed = track
            .presentation_pts(sample_index)
            .and_then(i64::checked_neg)
            .filter(|&ticks| ticks < i64::from(sample.duration))
            .ok_or_else(unsupported)?;
        if elapsed < 0 || sample.size != 4 {
            return Err(unsupported());
        }
        let entry = sample.description_index.checked_sub(1).and_then(|index| track.entries.get(index as usize));
        let Some(CodecConfig::Timecode(config)) = entry.map(|entry| &entry.codec) else {
            return Err(unsupported());
        };
        if config.flags & 8 != 0 || config.timescale == 0 || config.frame_duration == 0 || config.frames_per_second == 0 {
            return Err(unsupported());
        }
        let bytes = mp4.read_sample(&*self.src, index, sample_index).map_err(|error| VideoError::Container(error.to_string()))?;
        let bytes: [u8; 4] = bytes.try_into().map_err(|_| unsupported())?;
        let frame = i32::from_be_bytes(bytes);
        if frame < 0 && config.flags & 4 == 0 {
            return Err(unsupported());
        }
        let advance = i128::from(elapsed) * i128::from(config.timescale) / (i128::from(track.timescale) * i128::from(config.frame_duration));
        let frame = i64::try_from(i128::from(frame) + advance).map_err(|_| unsupported())?;
        Ok((frame, config.clone()))
    }

    /// Open a movie held in memory.
    pub fn open(bytes: impl Into<Arc<[u8]>>) -> Result<Movie> {
        let b: Arc<[u8]> = bytes.into();
        Movie::open_source(Arc::new(b))
    }

    /// Open a movie from any random-access source (e.g. a `std::fs::File` on native targets, so
    /// large movies are not read into memory).
    pub fn open_source(src: SharedSource) -> Result<Movie> {
        let mp4 = match isobmff::open(&*src) {
            Ok(file) => file,
            Err(error) => {
                // SMPTE ST 377-1 permits an MXF run-in of up to 64 KiB.
                let mut header = vec![0; src.len().min(65_536 + 16) as usize];
                if src.read_at(0, &mut header).is_ok() && mxf::sniff(&header) {
                    return Self::open_op1a(src);
                }
                return Err(VideoError::Container(error.to_string()));
            }
        };
        let track = mp4
            .tracks
            .iter()
            .position(|t| t.kind == TrackKind::Video && t.enabled && !t.samples.is_empty())
            .or_else(|| mp4.tracks.iter().position(|t| t.kind == TrackKind::Video && !t.samples.is_empty()))
            .ok_or(VideoError::NoVideoTrack)?;
        let has_audio = mp4.tracks.iter().any(|t| t.kind == TrackKind::Audio && !t.samples.is_empty());
        let t = mp4.tracks.get(track).ok_or(VideoError::NoVideoTrack)?;
        let ts = f64::from(t.timescale.max(1));
        let n = t.samples.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (t.samples.get(i).map_or(0, |s| s.pts), i));
        let mut rank = vec![0usize; n];
        for (p, &i) in order.iter().enumerate() {
            if let Some(r) = rank.get_mut(i) {
                *r = p;
            }
        }
        let times: Vec<f64> = order.iter().map(|&i| t.presentation_pts(i).unwrap_or(0) as f64 / ts).collect();
        let first = times.first().copied().unwrap_or(0.0);
        let end = order.iter().filter_map(|&i| Some(t.presentation_pts(i)?.saturating_add(i64::from(t.samples.get(i)?.duration)))).max().unwrap_or(0)
            as f64
            / ts;
        let duration = (end - first.min(0.0)).max(0.0);
        // Nominal rate: the most common sample duration.
        let mut durs: Vec<u32> = t.samples.iter().map(|s| s.duration).filter(|&d| d > 0).collect();
        durs.sort_unstable();
        let mut best = (0u32, 0usize);
        let mut k = 0;
        while k < durs.len() {
            let d = durs.get(k).copied().unwrap_or(0);
            let run = durs.iter().skip(k).take_while(|&&x| x == d).count().max(1);
            if run > best.1 {
                best = (d, run);
            }
            k += run;
        }
        let nominal_frame_rate = (t.timescale > 0 && best.0 > 0).then_some((t.timescale, best.0));
        let frame_rate = if best.0 > 0 {
            ts / f64::from(best.0)
        } else if duration > 0.0 {
            n as f64 / duration
        } else {
            0.0
        };
        let vp = t.video();
        let (mut width, mut height) = vp.map_or((t.width >> 16, t.height >> 16), |v| (u32::from(v.width), u32::from(v.height)));
        if width == 0 || height == 0 {
            (width, height) = (t.width >> 16, t.height >> 16);
        }
        let container_aspect = vp.and_then(|v| v.pixel_aspect).filter(|&(h, v)| h > 0 && v > 0).map(|(h, v)| f64::from(h) / f64::from(v));
        let mut pixel_aspect = container_aspect.unwrap_or(1.0);
        let (codec, name, detail) = match t.codec() {
            Some(CodecConfig::Avc(c)) => {
                let (ok, prof) = match c.profile {
                    66 => (true, "Baseline"),
                    77 => (true, "Main"),
                    88 => (true, "Extended"),
                    100 => (true, "High"),
                    110 => (false, "High 10"),
                    122 => (false, "High 4:2:2"),
                    244 => (false, "High 4:4:4"),
                    _ => (true, "?"),
                };
                let detail = format!("H.264 {prof}");
                if ok {
                    (Codec::H264 { avcc: c.to_bytes() }, "h264", detail)
                } else {
                    (Codec::Unsupported(format!("{detail} (only 8-bit 4:2:0 H.264 is supported)")), "h264", detail)
                }
            }
            Some(CodecConfig::Hevc(c)) => {
                let profile = match (c.general_profile_space, c.general_profile_idc) {
                    (0, 1) => Some("Main"),
                    (0, 2) => Some("Main 10"),
                    (0, 3) => Some("Main Still Picture"),
                    _ => None,
                };
                let max_depth = if c.general_profile_idc == 2 { 10 } else { 8 };
                if let Some(profile) = profile
                    && c.chroma_format_idc == 1
                    && matches!(c.bit_depth_luma, 8 | 10)
                    && c.bit_depth_chroma == c.bit_depth_luma
                    && c.bit_depth_luma <= max_depth
                {
                    (Codec::Hevc { hvcc: c.to_bytes() }, "hevc", format!("HEVC {profile}"))
                } else {
                    let detail = format!("HEVC profile {} ({}-bit, chroma format {})", c.general_profile_idc, c.bit_depth_luma, c.chroma_format_idc);
                    let reason = format!("{detail} is not supported (use 4:2:0 Main, Main 10 or Main Still Picture)");
                    (Codec::Unsupported(reason), "hevc", detail)
                }
            }
            Some(CodecConfig::Dnx { .. }) => match probe_dnx(&*src, t.samples.first()) {
                Ok(header) => {
                    (width, height) = dnx_dimensions(&header);
                    if container_aspect.is_none() && header.par.0 > 0 && header.par.1 > 0 {
                        pixel_aspect = f64::from(header.par.0) / f64::from(header.par.1);
                    }
                    let detail = dnx::cid_name(header.cid);
                    let name = if dnx::Profile::from_cid(header.cid).is_some() { "dnxhr" } else { "dnxhd" };
                    let codec = if let Err(error) = supported_dnx_picture(&header) {
                        Codec::Unsupported(error.to_string())
                    } else {
                        Codec::Dnx { cid: header.cid }
                    };
                    (codec, name, detail)
                }
                Err(error) => (Codec::Unsupported(error.to_string()), "vc3", "VC-3".into()),
            },
            Some(CodecConfig::ProRes { fourcc }) => {
                let f = fourcc.0;
                let flavour = match &f {
                    b"apco" => "422 Proxy",
                    b"apcs" => "422 LT",
                    b"apcn" => "422",
                    b"apch" => "422 HQ",
                    b"ap4h" => "4444",
                    b"ap4x" => "4444 XQ",
                    _ => "",
                };
                (Codec::ProRes, "prores", format!("Apple ProRes {flavour}"))
            }
            Some(CodecConfig::Jpeg { fourcc }) if &fourcc.0 != b"mjpb" => (Codec::Jpeg, "mjpeg", "Motion JPEG".to_string()),
            Some(other) => {
                let nm = other.name();
                (Codec::Unsupported(format!("{nm} pictures are not supported")), nm, nm.to_ascii_uppercase())
            }
            None => (Codec::Unsupported("the video track has no sample description".into()), "unknown", "unknown".into()),
        };
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(VideoError::Unsupported(format!("{width}x{height} is larger than SoundCraft decodes")));
        }
        let info = MovieInfo {
            width,
            height,
            pixel_aspect,
            duration,
            frame_rate,
            frame_count: n,
            codec: name.to_string(),
            codec_detail: detail,
            decodable: !matches!(codec, Codec::Unsupported(_)),
            has_audio,
            quicktime: mp4.is_quicktime,
        };
        Ok(Movie {
            src,
            container: Container::Iso(mp4),
            track,
            info,
            nominal_frame_rate,
            codec,
            order,
            rank,
            schedule: FrameSchedule { times: times.into(), duration },
            inter: None,
            preview_converter: None,
            cache: Lru::new(12),
            thumbs: Lru::new(256),
            decoded: 0,
        })
    }

    fn open_op1a(src: SharedSource) -> Result<Movie> {
        let file = mxf::open(&*src).map_err(|error| VideoError::Container(error.to_string()))?;
        if file.operational_pattern != (mxf::OperationalPattern::Generalized { item: 1, package: 1 }) {
            return Err(VideoError::Unsupported(format!("{} MXF picture import requires OP1a", file.operational_pattern.name())));
        }
        let mut pictures = file.tracks.iter().enumerate().filter(|(_, track)| track.kind == mxf::TrackKind::Picture);
        let (track, picture) = pictures.next().ok_or(VideoError::NoVideoTrack)?;
        if pictures.next().is_some() {
            return Err(VideoError::Unsupported("MXF picture import requires one picture track".into()));
        }
        if !matches!(picture.codec, mxf::Codec::ProRes { .. }) {
            return Err(VideoError::Unsupported(format!("OP1a MXF {} picture is unsupported (use ProRes)", picture.codec.name())));
        }
        let descriptor = picture.picture.as_ref().ok_or_else(|| VideoError::Container("MXF picture descriptor is missing".into()))?;
        let (width, height) = (descriptor.frame_width(), descriptor.frame_height());
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(VideoError::Unsupported(format!("MXF picture size {width}x{height} cannot be shown")));
        }
        let invalid_rate = || VideoError::Container("invalid MXF picture edit rate".into());
        if !picture.edit_rate.is_valid() {
            return Err(invalid_rate());
        }
        let num = u32::try_from(picture.edit_rate.num).map_err(|_| invalid_rate())?;
        let den = u32::try_from(picture.edit_rate.den).map_err(|_| invalid_rate())?;
        let frame_rate = f64::from(num) / f64::from(den);
        let invalid_range = || VideoError::Container("MXF picture presentation range exceeds its stored essence".into());
        let first = usize::try_from(picture.first_edit_unit()).map_err(|_| invalid_range())?;
        let end = match picture.duration {
            Some(duration) => first.checked_add(usize::try_from(duration).map_err(|_| invalid_range())?).ok_or_else(invalid_range)?,
            None => picture.display_order.len(),
        };
        let order = picture.display_order.get(first..end).filter(|order| !order.is_empty()).ok_or_else(invalid_range)?.to_vec();
        let frame_count = order.len();
        let times = (0..frame_count).map(|index| index as f64 * f64::from(den) / f64::from(num)).collect::<Vec<_>>();
        let duration = frame_count as f64 * f64::from(den) / f64::from(num);
        let pixel_aspect =
            if descriptor.aspect_ratio.is_valid() { descriptor.aspect_ratio.as_f64() * f64::from(height) / f64::from(width) } else { 1.0 };
        let has_audio = file.tracks.iter().any(|track| track.kind == mxf::TrackKind::Sound && !track.chunks.is_empty());
        let info = MovieInfo {
            width,
            height,
            pixel_aspect,
            duration,
            frame_rate,
            frame_count,
            codec: "prores".into(),
            codec_detail: "ProRes in OP1a MXF".into(),
            decodable: true,
            has_audio,
            quicktime: false,
        };
        Ok(Self {
            src,
            container: Container::Op1a(file),
            track,
            info,
            nominal_frame_rate: Some((num, den)),
            codec: Codec::ProRes,
            order,
            rank: Vec::new(),
            schedule: FrameSchedule { times: times.into(), duration },
            inter: None,
            preview_converter: None,
            cache: Lru::new(12),
            thumbs: Lru::new(256),
            decoded: 0,
        })
    }

    pub fn info(&self) -> &MovieInfo {
        &self.info
    }

    /// Exact nominal frames per second (numerator, denominator), when the container
    /// provides usable sample durations and a timescale.
    pub fn nominal_frame_rate(&self) -> Option<(u32, u32)> {
        self.nominal_frame_rate
    }

    /// Frames kept decoded (full size). Thumbnails have their own cache.
    pub fn set_cache_frames(&mut self, n: usize) {
        self.cache.cap = n.clamp(1, 512);
    }

    /// The frame shown at `secs` (presentation index), or `None` before the first / after the
    /// last frame.
    pub fn frame_index_at(&self, secs: f64) -> Option<usize> {
        self.schedule.frame_at(secs)
    }

    /// Share the presentation index without sharing decoder state.
    pub fn frame_schedule(&self) -> FrameSchedule {
        self.schedule.clone()
    }

    /// Presentation time (seconds) of frame `index`.
    pub fn frame_time(&self, index: usize) -> Option<f64> {
        self.schedule.times.get(index).copied()
    }

    /// Whether this decoder produces a supported planar picture for preview conversion.
    pub fn supports_preview_conversion(&self) -> bool {
        matches!(self.codec, Codec::Dnx { .. } | Codec::ProRes | Codec::H264 { .. } | Codec::Hevc { .. })
    }

    /// Choose the preview pixel processor. Retain the source index and codec state but
    /// discard cached RGBA when changing processor so the next frame uses the new path.
    pub fn set_preview_converter(&mut self, converter: Option<Arc<dyn PlaneConverter>>) {
        let same = match (&self.preview_converter, &converter) {
            (Some(previous), Some(next)) => Arc::ptr_eq(previous, next),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.cache.items.clear();
            self.preview_converter = converter;
        }
    }

    fn preview_rgba(&self, planes: &Planes<'_>, matrix: &Matrix, step: usize) -> Vec<u8> {
        let output_size = planes.width.div_ceil(step).checked_mul(planes.height.div_ceil(step)).and_then(|n| n.checked_mul(4));
        self.preview_converter
            .as_ref()
            .and_then(|processor| processor.rgba(planes, *matrix, step))
            .filter(|bytes| Some(bytes.len()) == output_size)
            .unwrap_or_else(|| planar_to_rgba_at_step(planes, matrix, step))
    }

    /// Decode the frame shown at `secs` (full size).
    pub fn frame_at(&mut self, secs: f64) -> Result<Arc<Frame>> {
        self.preview_frame_at(secs, PreviewQuality::Full)
    }

    /// Show the presentation frame at this source time, converting only the needed preview pixels.
    pub fn preview_frame_at(&mut self, secs: f64, quality: PreviewQuality) -> Result<Arc<Frame>> {
        let i = self.frame_index_at(secs).ok_or(VideoError::OutOfRange)?;
        self.preview_frame(i, quality)
    }

    /// True if frame `index` is in the cache (no decoding needed).
    pub fn is_cached(&self, index: usize) -> bool {
        self.cache.contains((index, PreviewQuality::Full))
    }

    /// Decode frame `index` (presentation order), using the cache and decoding forward from the
    /// previous keyframe when needed.
    pub fn frame(&mut self, index: usize) -> Result<Arc<Frame>> {
        self.preview_frame(index, PreviewQuality::Full)
    }

    /// Prepare a known presentation frame at the requested preview quality.
    pub fn preview_frame(&mut self, index: usize, quality: PreviewQuality) -> Result<Arc<Frame>> {
        if index >= self.order.len() {
            return Err(VideoError::OutOfRange);
        }
        if let Some(f) = self.cache.get((index, quality)) {
            return Ok(f);
        }
        let f = match &self.codec {
            Codec::Unsupported(why) => return Err(VideoError::Unsupported(why.clone())),
            Codec::Dnx { .. } | Codec::ProRes | Codec::Jpeg => {
                let s = self.order.get(index).copied().ok_or(VideoError::OutOfRange)?;
                Arc::new(self.decode_intra(s, index, quality)?)
            }
            Codec::H264 { .. } | Codec::Hevc { .. } => self.decode_inter(index, quality)?,
        };
        self.cache.put((index, quality), Arc::clone(&f));
        Ok(f)
    }

    /// A small picture for the timeline at `secs`, at most `max_h` pixels high. For long-GOP
    /// codecs this is the keyframe at or before `secs` (cheap: one picture is decoded).
    pub fn thumbnail_at(&mut self, secs: f64, max_h: u32) -> Result<Arc<Frame>> {
        let i = self.frame_index_at(secs).ok_or(VideoError::OutOfRange)?;
        let max_h = max_h.clamp(4, 1080);
        let key = match self.codec {
            Codec::H264 { .. } | Codec::Hevc { .. } => {
                let s = self.order.get(i).copied().ok_or(VideoError::OutOfRange)?;
                let k = self.container.sync_before(self.track, s);
                self.rank.get(k).copied().unwrap_or(i)
            }
            _ => i,
        };
        if let Some(f) = self.thumbs.get((key, max_h)) {
            return Ok(f);
        }
        let full = if let Some(f) = self.cache.get((key, PreviewQuality::Full)) {
            f
        } else {
            match &self.codec {
                Codec::Unsupported(why) => return Err(VideoError::Unsupported(why.clone())),
                Codec::H264 { avcc } => {
                    let avcc = avcc.clone();
                    let s = self.order.get(key).copied().ok_or(VideoError::OutOfRange)?;
                    Arc::new(self.decode_h264_single(&avcc, s, key)?)
                }
                Codec::Hevc { .. } => self.preview_frame(key, PreviewQuality::Full)?,
                _ => {
                    let s = self.order.get(key).copied().ok_or(VideoError::OutOfRange)?;
                    Arc::new(self.decode_intra(s, key, PreviewQuality::Full)?)
                }
            }
        };
        let w = (f64::from(max_h) * self.info.display_aspect()).round().clamp(1.0, 4096.0) as u32;
        let t = Arc::new(full.fit(w, max_h));
        self.thumbs.put((key, max_h), Arc::clone(&t));
        Ok(t)
    }

    /// `count` evenly spaced thumbnails across the movie (time, picture).
    pub fn thumbnails(&mut self, count: usize, max_h: u32) -> Vec<(f64, Result<Arc<Frame>>)> {
        let count = count.clamp(1, 1000);
        let d = self.info.duration;
        (0..count)
            .map(|k| {
                let t = d * k as f64 / count as f64;
                (t, self.thumbnail_at(t, max_h))
            })
            .collect()
    }

    /// Size the sample table declares for `sample` (0 when there is none).
    fn declared_size(&self, sample: usize) -> usize {
        self.container.size(self.track, sample) as usize
    }

    fn read(&self, sample: usize) -> Result<Vec<u8>> {
        let size = self.container.size(self.track, sample);
        if size > 256 << 20 {
            return Err(VideoError::Decode("sample larger than 256 MiB".into()));
        }
        self.container.read(&*self.src, self.track, sample)
    }

    fn decode_intra(&mut self, sample: usize, index: usize, quality: PreviewQuality) -> Result<Frame> {
        let data = self.read(sample)?;
        let time = self.frame_time(index).unwrap_or(0.0);
        self.decoded += 1;
        match self.codec {
            Codec::Dnx { cid } => {
                let header = dnx::probe(&data).map_err(|error| VideoError::Decode(error.to_string()))?;
                supported_dnx_picture(&header)?;
                let (w, h) = dnx_dimensions(&header);
                if header.cid != cid || (w, h) != (self.info.width, self.info.height) {
                    return Err(VideoError::Unsupported("VC-3 compression ID or raster changed within the picture track".into()));
                }
                let options = dnx::DecodeOptions { threads: false, ..Default::default() };
                let frame = dnx::decode_frame_with(&data, &options).map_err(|error| VideoError::Decode(error.to_string()))?;
                let shift = frame.bit_depth.saturating_sub(8);
                let preview = |plane: &[u16]| plane.iter().map(|value| (value >> shift).min(255) as u8).collect::<Vec<_>>();
                let (y, u, v) = (preview(&frame.y), preview(&frame.cb), preview(&frame.cr));
                let matrix = Matrix::for_code(if frame.color_volume == dnx::ColorVolume::Bt2020Ncl { 9 } else { 1 }, frame.height, false);
                let rgba = self.preview_rgba(
                    &Planes {
                        width: frame.width as usize,
                        height: frame.height as usize,
                        y: &y,
                        y_stride: frame.width as usize,
                        u: &u,
                        v: &v,
                        uv_stride: frame.chroma_width() as usize,
                        cx: 2,
                        cy: 1,
                    },
                    &matrix,
                    quality.step(),
                );
                let (width, height) = quality.raster(frame.width, frame.height);
                Ok(Frame { width, height, rgba, index, time })
            }
            Codec::ProRes => {
                let (hdr, ..) = crate::prores::FrameHeader::parse(&data).map_err(|e| VideoError::Decode(e.to_string()))?;
                let (w, h) = (u32::from(hdr.width), u32::from(hdr.height));
                if (w, h) != (self.info.width, self.info.height) {
                    return Err(VideoError::Decode(format!("{w}x{h} frame in a {}x{} track", self.info.width, self.info.height)));
                }
                let opts = crate::prores::DecodeOptions { bit_depth: Some(8), threads: false };
                let limits = crate::prores::DecodeLimits { max_pixels: MAX_PIXELS, max_frame_bytes: 512 * 1024 * 1024 };
                let f = crate::prores::decode_frame_with_limits(&data, &opts, &limits).map_err(|e| VideoError::Decode(e.to_string()))?;
                let (w, h) = (f.width as usize, f.height as usize);
                let cw = f.chroma_width() as usize;
                let narrow = |p: &[u16]| p.iter().map(|&v| v.min(255) as u8).collect::<Vec<u8>>();
                let (y, u, v) = (narrow(&f.y), narrow(&f.cb), narrow(&f.cr));
                let cx = if cw < w { 2 } else { 1 };
                let m = Matrix::for_code(f.color.matrix, f.height, false);
                let rgba = self.preview_rgba(
                    &Planes { width: w, height: h, y: &y, y_stride: w, u: &u, v: &v, uv_stride: cw, cx, cy: 1 },
                    &m,
                    quality.step(),
                );
                let (width, height) = quality.raster(f.width, f.height);
                Ok(Frame { width, height, rgba, index, time })
            }
            Codec::Jpeg => {
                // The frame's own size is checked from its header before a pixel is decoded: a frame may
                // differ from the track's size (as before), but not exceed `MAX_PIXELS`.
                let decoded = craft_video::mjpeg::Decoder::new().max_pixels(MAX_PIXELS).decode(&data).map_err(|e| match e {
                    craft_video::mjpeg::Error::Limit(_) => VideoError::Decode("picture too large".into()),
                    e => VideoError::Decode(e.to_string()),
                })?;
                let rgba = if quality == PreviewQuality::Full { mjpeg_rgba(&decoded)? } else { mjpeg_draft_rgba(&decoded)? };
                let (width, height) = quality.raster(decoded.width, decoded.height);
                Ok(Frame { width, height, rgba, index, time })
            }
            _ => Err(VideoError::Unsupported("not an intra-frame codec".into())),
        }
    }

    fn h264_to_frame(&self, p: &crate::h264::Picture, index: usize, quality: PreviewQuality) -> Frame {
        let m = Matrix::for_code(p.color.matrix, p.height, p.color.full_range);
        let rgba = self.preview_rgba(
            &Planes {
                width: p.width as usize,
                height: p.height as usize,
                y: &p.y,
                y_stride: p.y_stride,
                u: &p.u,
                v: &p.v,
                uv_stride: p.uv_stride,
                cx: 2,
                cy: 2,
            },
            &m,
            quality.step(),
        );
        let (width, height) = quality.raster(p.width, p.height);
        Frame { width, height, rgba, index, time: self.frame_time(index).unwrap_or(0.0) }
    }

    fn hevc_to_frame(&self, picture: &hevc::Picture, index: usize, quality: PreviewQuality) -> Result<Frame> {
        if u64::from(picture.width) * u64::from(picture.height) > MAX_PIXELS {
            return Err(VideoError::Unsupported(format!("HEVC picture {}x{} exceeds the preview size limit", picture.width, picture.height)));
        }
        if picture.chroma != hevc::ChromaFormat::C420 || !matches!(picture.bit_depth, 8 | 10) || picture.bit_depth_chroma != picture.bit_depth {
            return Err(VideoError::Unsupported("HEVC preview requires 8- or 10-bit 4:2:0 pictures".into()));
        }
        fn preview_plane(plane: &hevc::Plane, depth: u32) -> Cow<'_, [u8]> {
            match plane {
                hevc::Plane::U8(data) => Cow::Borrowed(data),
                hevc::Plane::U16(data) => Cow::Owned(data.iter().map(|&value| (value >> depth.saturating_sub(8)).min(255) as u8).collect()),
            }
        }
        let y = preview_plane(&picture.y, picture.bit_depth);
        let u = preview_plane(&picture.u, picture.bit_depth_chroma);
        let v = preview_plane(&picture.v, picture.bit_depth_chroma);
        let matrix = Matrix::for_code(picture.color.matrix, picture.height, picture.color.full_range);
        let rgba = self.preview_rgba(
            &Planes {
                width: picture.width as usize,
                height: picture.height as usize,
                y: &y,
                y_stride: picture.y_stride,
                u: &u,
                v: &v,
                uv_stride: picture.uv_stride,
                cx: 2,
                cy: 2,
            },
            &matrix,
            quality.step(),
        );
        let (width, height) = quality.raster(picture.width, picture.height);
        Ok(Frame { width, height, rgba, index, time: self.frame_time(index).unwrap_or(0.0) })
    }

    /// Decode one sample with a fresh decoder (keyframe thumbnails).
    fn decode_h264_single(&mut self, avcc: &[u8], sample: usize, index: usize) -> Result<Frame> {
        let mut dec = crate::h264::Decoder::from_avcc(avcc).map_err(|e| VideoError::Decode(e.to_string()))?;
        dec.set_max_picture_luma_samples(MAX_PIXELS);
        let data = self.read(sample)?;
        let mut pics = dec.decode(&data, index as i64).map_err(|e| VideoError::Decode(e.to_string()))?;
        pics.extend(dec.flush());
        self.decoded += 1;
        let p = pics.iter().find(|p| p.pts == index as i64).or(pics.first()).ok_or_else(|| VideoError::Decode("no picture decoded".into()))?;
        Ok(self.h264_to_frame(p, index, PreviewQuality::Full))
    }

    /// Most sample bytes one frame request feeds the decoder (eight samples at the 256 MiB cap):
    /// a request decodes from the previous keyframe, and a sample table whose entries all name
    /// one large payload would otherwise read and parse it once per sample.
    const MAX_REQUEST_BYTES: usize = 2 << 30;
    /// Most samples one frame request feeds without a picture coming out: the reorder depth is
    /// at most 16, so a stream that produces nothing for this long will produce nothing.
    const MAX_SAMPLES_WITHOUT_PICTURE: usize = 256;

    fn decode_inter(&mut self, index: usize, quality: PreviewQuality) -> Result<Arc<Frame>> {
        let target = self.order.get(index).copied().ok_or(VideoError::OutOfRange)?;
        let key = {
            let key = self.container.sync_before(self.track, target);
            // An HEVC open GOP may put leading pictures before its random-access picture
            // in presentation order. Seek from the previous group to decode those pictures.
            if matches!(&self.codec, Codec::Hevc { .. }) && key > 0 && self.rank.get(key).is_some_and(|&rank| index < rank) {
                self.container.sync_before(self.track, key - 1)
            } else {
                key
            }
        };
        let resume = self
            .inter
            .as_ref()
            .is_some_and(|st| st.ready.contains_key(&index) || (key < st.next && st.next != usize::MAX && st.last_out.is_none_or(|lo| lo < index)));
        if !resume {
            let dec = match &self.codec {
                Codec::H264 { avcc } => {
                    let mut decoder = crate::h264::Decoder::from_avcc(avcc).map_err(|error| VideoError::Decode(error.to_string()))?;
                    decoder.set_max_picture_luma_samples(MAX_PIXELS);
                    InterDecoder::H264(Box::new(decoder))
                }
                Codec::Hevc { hvcc } => {
                    let mut decoder = hevc::Decoder::with_threads(1);
                    decoder.configure_hvcc(hvcc).map_err(hevc_error)?;
                    InterDecoder::Hevc(Box::new(decoder))
                }
                _ => return Err(VideoError::Unsupported("not an inter-frame codec".into())),
            };
            self.inter = Some(InterState { dec, next: key, last_out: None, ready: std::collections::BTreeMap::new() });
        }
        let total = self.order.len();
        let mut last_err = None;
        let (mut fed, mut without_picture) = (0usize, 0usize);
        // Bounded: each iteration feeds one sample, or flushes once at the end.
        for _ in 0..=total.saturating_add(1) {
            let Some(st) = self.inter.as_mut() else { break };
            st.ready.retain(|q, _| *q >= index);
            if let Some(p) = st.ready.remove(&index) {
                let frame = match p {
                    InterPicture::H264(picture) => self.h264_to_frame(&picture, index, quality),
                    InterPicture::Hevc(picture) => self.hevc_to_frame(&picture, index, quality)?,
                };
                return Ok(Arc::new(frame));
            }
            if st.next == usize::MAX {
                break;
            }
            let pics = if st.next < total {
                let s = st.next;
                st.next += 1;
                let pts = self.rank.get(s).copied().unwrap_or(0) as i64;
                // The declared size is checked before the read allocates it. An error leaves no decoder
                // behind that has stepped past this sample: the next request starts from its keyframe.
                if fed.saturating_add(self.declared_size(s)) > Self::MAX_REQUEST_BYTES {
                    self.inter = None;
                    return Err(VideoError::Decode(format!("frame {index} needs more than {} MiB of samples", Self::MAX_REQUEST_BYTES >> 20)));
                }
                let data = match self.read(s) {
                    Ok(d) => d,
                    // an unreadable sample is skipped, as before, and counts as a sample without a picture: the
                    // request's byte and no-picture budgets bound the walk
                    Err(e) => {
                        last_err = Some(e);
                        without_picture += 1;
                        if without_picture > Self::MAX_SAMPLES_WITHOUT_PICTURE {
                            return Err(VideoError::Decode(format!(
                                "no picture in {} samples before frame {index}",
                                Self::MAX_SAMPLES_WITHOUT_PICTURE
                            )));
                        }
                        continue;
                    }
                };
                fed = fed.saturating_add(data.len());
                let Some(st) = self.inter.as_mut() else { break };
                match st.dec.decode(&data, pts) {
                    Ok(p) => p,
                    Err(error @ VideoError::Unsupported(_)) => return Err(error),
                    Err(e) => {
                        // Corrupt access unit: skip it (the decoder conceals what it can).
                        last_err = Some(e);
                        Vec::new()
                    }
                }
            } else {
                st.next = usize::MAX;
                st.dec.flush()?
            };
            let Some(st) = self.inter.as_mut() else { break };
            without_picture = if pics.is_empty() { without_picture + 1 } else { 0 };
            if without_picture > Self::MAX_SAMPLES_WITHOUT_PICTURE {
                return Err(VideoError::Decode(format!("no picture in {} samples before frame {index}", Self::MAX_SAMPLES_WITHOUT_PICTURE)));
            }
            for p in pics {
                let q = usize::try_from(p.pts()).unwrap_or(usize::MAX);
                st.last_out = Some(q);
                self.decoded += 1;
                if q >= index {
                    st.ready.insert(q, p);
                }
            }
            // Pictures waiting for a later request (bounded by the reorder depth in practice).
            while st.ready.len() > 32 {
                st.ready.pop_last();
            }
        }
        Err(last_err.unwrap_or_else(|| VideoError::Decode(format!("frame {index} was not produced"))))
    }
}

/// A decoded Motion JPEG picture as RGBA8: grey is spread over R, G and B, and 12-bit samples
/// (scaled to 16 bits by the decoder) keep their top 8 bits.
pub(crate) fn mjpeg_rgba(frame: &craft_video::mjpeg::Frame) -> Result<Vec<u8>> {
    let channels = usize::from(frame.channels);
    if channels != 1 && channels != 3 {
        return Err(VideoError::Decode(format!("{channels}-channel Motion JPEG picture")));
    }
    let samples: Vec<u8> = match &frame.samples {
        craft_video::mjpeg::Samples::U8(p) => p.clone(),
        craft_video::mjpeg::Samples::U16(p) => p.iter().map(|&v| (v >> 8) as u8).collect(),
    };
    Ok(samples
        .chunks_exact(channels)
        .flat_map(|px| match *px {
            [g] => [g, g, g, 255],
            [r, g, b] => [r, g, b, 255],
            _ => [0, 0, 0, 255],
        })
        .collect())
}

fn mjpeg_draft_rgba(frame: &craft_video::mjpeg::Frame) -> Result<Vec<u8>> {
    let channels = usize::from(frame.channels);
    if channels != 1 && channels != 3 {
        return Err(VideoError::Decode(format!("{channels}-channel Motion JPEG picture")));
    }
    let (width, height) = PreviewQuality::Draft.raster(frame.width, frame.height);
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    let sample = |index: usize| match &frame.samples {
        craft_video::mjpeg::Samples::U8(samples) => samples.get(index).copied(),
        craft_video::mjpeg::Samples::U16(samples) => samples.get(index).map(|&value| (value >> 8) as u8),
    };
    for row in (0..frame.height as usize).step_by(2) {
        for col in (0..frame.width as usize).step_by(2) {
            let at = (row * frame.width as usize + col) * channels;
            let red = sample(at).ok_or_else(|| VideoError::Decode("short Motion JPEG picture".into()))?;
            let (green, blue) = if channels == 1 { (red, red) } else { (sample(at + 1).unwrap_or(red), sample(at + 2).unwrap_or(red)) };
            rgba.extend_from_slice(&[red, green, blue, 255]);
        }
    }
    Ok(rgba)
}
