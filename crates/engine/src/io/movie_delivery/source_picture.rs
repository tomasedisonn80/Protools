//! Compressed picture delivery for full, constant-rate source clips.

use super::{bad, io_error};
use crate::Result;
use soundcraft_model::VideoSource;
use soundcraft_video::isobmff::{self, ByteSource, CodecConfig, Mp4File, SampleEntry, TrackKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) struct SourcePicture {
    path: PathBuf,
    bytes: Arc<dyn ByteSource + Send + Sync>,
    index: Mp4File,
    track: usize,
}

impl SourcePicture {
    pub(super) fn new(source: &VideoSource, clock: u32, duration: u32, frames: i64) -> Result<(Self, SampleEntry)> {
        let path = Path::new(&source.path);
        if let Some(reason) = &source.offline {
            return Err(io_error(path, reason));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let bytes: Arc<dyn ByteSource + Send + Sync> = Arc::new(crate::io::open_checked_file(path)?.0);
        #[cfg(target_arch = "wasm32")]
        let bytes: Arc<dyn ByteSource + Send + Sync> = Arc::new(crate::io::read_file(path)?);
        let index = isobmff::open(Arc::clone(&bytes)).map_err(|err| io_error(path, format!("source picture needs a readable MOV or MP4: {err}")))?;
        let (track, picture) = index
            .tracks
            .iter()
            .enumerate()
            .find(|(_, track)| track.kind == TrackKind::Video)
            .ok_or_else(|| bad("source picture has no video stream"))?;
        let [entry] = picture.entries.as_slice() else {
            return Err(bad("source picture needs one compressed picture format"));
        };
        if !matches!(entry.codec, CodecConfig::Avc(_) | CodecConfig::ProRes { .. } | CodecConfig::Jpeg { .. }) || entry.data_reference_index != 1 {
            return Err(bad("source picture supports self-contained H.264, ProRes and Motion JPEG"));
        }
        let identity = [65536, 0, 0, 0, 65536, 0, 0, 0, 1073741824];
        if picture.matrix != identity || !picture.edits.is_empty() || !picture.sample_groups.is_empty() {
            return Err(bad("source picture cannot copy a rotated, edited or grouped video stream"));
        }
        if picture.samples.len() as i64 != frames || picture.samples.first().is_none_or(|sample| !sample.is_sync) {
            return Err(bad("source picture needs the full original frame count and a starting keyframe"));
        }
        let mut dts = 0_i64;
        for sample in &picture.samples {
            if u64::from(sample.duration) * u64::from(clock) != u64::from(duration) * u64::from(picture.timescale)
                || sample.dts != dts
                || sample.pts != dts
                || sample.description_index != 1
            {
                return Err(bad("source picture needs the session frame rate with constant frame durations and decode-order presentation"));
            }
            dts += i64::from(sample.duration);
        }
        let entry = entry.clone();
        Ok((Self { path: path.to_owned(), bytes, index, track }, entry))
    }

    pub(super) fn packet(&self, number: usize) -> Result<(Vec<u8>, bool)> {
        let packet = self.index.read_sample(&self.bytes, self.track, number).map_err(|err| io_error(&self.path, err))?;
        Ok((packet, self.index.tracks[self.track].samples[number].is_sync))
    }
}
