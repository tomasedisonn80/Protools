//! Picture encoders used by the movie bounce. Source-packet copies bypass both encoders.

use super::{bad, io_error};
use crate::Result;
use serde::Serialize;
use soundcraft_video::isobmff::{AvcConfig, ColorInfo, SampleEntry};
use soundcraft_video::{h264_encoder as avc, mjpeg};
use std::path::Path;

/// Compressed picture for rendered movies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MoviePictureCodec {
    #[default]
    Mjpeg,
    H264,
}

impl MoviePictureCodec {
    pub fn id(self) -> &'static str {
        match self {
            Self::Mjpeg => "mjpeg",
            Self::H264 => "h264",
        }
    }
}

/// SDR video color encodings available for rendered H.264 picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MovieColorSpace {
    #[default]
    Rec709Limited,
    Rec709Full,
}

impl MovieColorSpace {
    pub fn id(self) -> &'static str {
        match self {
            Self::Rec709Limited => "rec709_limited",
            Self::Rec709Full => "rec709_full",
        }
    }
}

/// Supported H.264 video bitrate targets (kbit/s).
pub const MOVIE_BITRATE_RANGE: std::ops::RangeInclusive<u32> = 64..=100_000;

pub(super) enum PictureEncoder {
    Jpeg(mjpeg::Encoder),
    H264(Box<AvcEncoder>),
}

pub(super) struct AvcEncoder {
    encoder: avc::Encoder,
    planes: Yuv420,
}

impl PictureEncoder {
    pub(super) fn new(
        codec: MoviePictureCodec,
        rate: Option<u32>,
        color_space: Option<MovieColorSpace>,
        (width, height): (u32, u32),
        fps: (u32, u32),
        path: &Path,
    ) -> Result<(Self, SampleEntry)> {
        if codec == MoviePictureCodec::Mjpeg {
            if rate.is_some() {
                return Err(bad("target picture bitrate is available with H.264"));
            }
            return Ok((Self::Jpeg(mjpeg::Encoder::default()), SampleEntry::jpeg(width as u16, height as u16)));
        }
        if rate.is_some_and(|rate| !MOVIE_BITRATE_RANGE.contains(&rate)) {
            return Err(bad("picture bitrate must be 64 to 100,000 kbit/s"));
        }
        let mut config = avc::EncoderConfig::new(width, height, fps.0, fps.1);
        config.color.full_range = color_space == Some(MovieColorSpace::Rec709Full);
        config.bframes = 0;
        config.threads = 1;
        config.format = avc::PacketFormat::LengthPrefixed;
        config.rate = rate.map_or(avc::RateControl::Crf(23.0), |kbps| avc::RateControl::Cbr { kbps });
        let color = config.color;
        let encoder = avc::Encoder::new(config).map_err(|err| io_error(path, err))?;
        let entry = AvcConfig::parse(&encoder.avcc()).map_err(|err| io_error(path, err))?;
        let mut entry = SampleEntry::avc(entry, width as u16, height as u16);
        if let Some(video) = entry.video.as_mut() {
            video.color = Some(ColorInfo::Nclx {
                primaries: u16::from(color.primaries),
                transfer: u16::from(color.transfer),
                matrix: u16::from(color.matrix),
                full_range: color.full_range,
            });
        }
        let planes = Yuv420::new(width as usize, height as usize, color.full_range);
        Ok((Self::H264(Box::new(AvcEncoder { encoder, planes })), entry))
    }

    pub(super) fn encode(&mut self, path: &Path, (width, height): (u32, u32), rgba: &[u8], index: i64) -> Result<(Vec<u8>, bool)> {
        match self {
            Self::Jpeg(encoder) => encoder.encode(width, height, 4, rgba).map(|packet| (packet, true)).map_err(|err| io_error(path, err)),
            Self::H264(avc) => {
                let frame = avc.planes.convert(rgba);
                let mut packets = avc.encoder.encode(&frame, index).map_err(|err| io_error(path, err))?;
                let packet = packets
                    .pop()
                    .filter(|p| p.pts == index && p.dts == index && packets.is_empty())
                    .ok_or_else(|| bad("H.264 encoder did not return one picture in presentation order"))?;
                Ok((packet.data, packet.keyframe))
            }
        }
    }
}

struct Yuv420 {
    width: usize,
    height: usize,
    full_range: bool,
    y: Vec<u8>,
    cb: Vec<u8>,
    cr: Vec<u8>,
}

impl Yuv420 {
    fn new(width: usize, height: usize, full_range: bool) -> Self {
        Self { width, height, full_range, y: vec![0; width * height], cb: vec![0; width * height / 4], cr: vec![0; width * height / 4] }
    }

    // Rec.709 nonlinear RGB to Y'CbCr (ITU-R BT.709). Average each 2×2 group for 4:2:0.
    fn convert(&mut self, rgba: &[u8]) -> avc::YuvFrame<'_> {
        let cw = self.width / 2;
        let (luma_offset, luma_scale, chroma_scale) = if self.full_range { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) };
        for row in (0..self.height).step_by(2) {
            for column in (0..self.width).step_by(2) {
                let mut cb = 0.0_f32;
                let mut cr = 0.0_f32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let at = (row + dy) * self.width + column + dx;
                        let offset = at * 4;
                        let r = f32::from(rgba[offset]) / 255.0;
                        let g = f32::from(rgba[offset + 1]) / 255.0;
                        let b = f32::from(rgba[offset + 2]) / 255.0;
                        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                        self.y[at] = (luma_offset + luma_scale * y).round() as u8;
                        cb += (b - y) / 1.8556;
                        cr += (r - y) / 1.5748;
                    }
                }
                let at = row / 2 * cw + column / 2;
                self.cb[at] = (128.0 + chroma_scale * 0.25 * cb).round() as u8;
                self.cr[at] = (128.0 + chroma_scale * 0.25 * cr).round() as u8;
            }
        }
        avc::YuvFrame { y: &self.y, u: &self.cb, v: &self.cr, y_stride: self.width, uv_stride: cw }
    }
}
