//! Share an active audio playlist, with no portable session wrapper or implicit track dependencies.
mod client;
mod storage;

use super::Error;
pub(super) use client::specs;
use serde::{Deserialize, Serialize};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, ClipId, SourceId};
use soundcraft_time::MAX_POSITION;
use std::collections::BTreeMap;
pub(super) use storage::dispatch;

const BLOCK_FRAMES: usize = 4096;
const MAX_CHANNELS: usize = 8;
const MAX_BLOB: usize = BLOCK_FRAMES * MAX_CHANNELS * size_of::<f32>();
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_CLIPS: usize = 128;
const MAX_TRACKS: usize = 32;
const MAX_REVISIONS: usize = 8;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Snapshot {
    name: String,
    format: ChannelFormat,
    color: [u8; 3],
    hz: u32,
    clips: Vec<SharedClip>,
}

#[derive(Clone, Serialize, Deserialize)]
struct SharedClip {
    clip: Clip,
    channels: u8,
    blocks: Vec<String>,
}

impl Snapshot {
    fn manifest(&self) -> Result<BTreeMap<&str, usize>, Error> {
        if !super::is_text(&self.name, 200)
            || !(8_000..=384_000).contains(&self.hz)
            || self.clips.len() > MAX_CLIPS
            || self.format.channels() > MAX_CHANNELS
        {
            return Err(Error::InvalidInput);
        }
        let mut bytes = 0usize;
        let mut blobs = BTreeMap::new();
        for item in &self.clips {
            let clip = &item.clip;
            let channels = usize::from(item.channels);
            let frames = usize::try_from(clip.length).map_err(|_| Error::InvalidInput)?;
            if !(1..=MAX_CHANNELS).contains(&channels)
                || frames == 0
                || clip.start.abs_diff(0) > MAX_POSITION as u64
                || clip.end() > MAX_POSITION
                || !matches!(clip.content, ClipContent::Audio { source: SourceId(0), offset: 0 })
                || clip.id != ClipId(0)
                || clip.stretch != 1.0
                || clip.group.is_some()
                || clip.loop_id.is_some()
                || clip.auto_name.is_some()
                || !super::is_text(&clip.name, 200)
                || clip.gain_env.len() > 512
                || !clip.gain_db.is_finite()
                || !valid_fade(&clip.fade_in, clip.length)
                || !valid_fade(&clip.fade_out, clip.length)
                || clip.gain_env.iter().any(|(pos, db)| *pos < 0 || *pos > clip.length || !db.is_finite())
                || item.blocks.len() != frames.div_ceil(BLOCK_FRAMES)
            {
                return Err(Error::InvalidInput);
            }
            let frame_bytes = channels * size_of::<f32>();
            bytes = bytes.saturating_add(frames.saturating_mul(frame_bytes));
            if bytes > MAX_BYTES {
                return Err(Error::Limit);
            }
            for (index, digest) in item.blocks.iter().enumerate() {
                let size = (frames - index * BLOCK_FRAMES).min(BLOCK_FRAMES) * frame_bytes;
                if !valid_digest(digest) || blobs.insert(digest.as_str(), size).is_some_and(|prior| prior != size) {
                    return Err(Error::InvalidInput);
                }
            }
        }
        Ok(blobs)
    }
}

fn valid_fade(fade: &soundcraft_model::Fade, length: i64) -> bool {
    (0..=length).contains(&fade.len) && fade.curvature.is_finite() && (-1.0..=1.0).contains(&fade.curvature)
}

fn valid_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum Action {
    List,
    Probe { hashes: Vec<String> },
    Put { hash: String, bytes: Vec<u8> },
    Get { hash: String },
    Share { snapshot: Snapshot },
    Publish { key: String, base: u64, snapshot: Snapshot },
    CheckPublish { key: String, base: u64 },
    Review { key: String, revision: u64 },
    RequestOwnership { key: String },
    TransferOwnership { key: String, member: String },
}

#[derive(Serialize, Deserialize)]
pub(super) struct SharedTrack {
    pub(super) owner: String,
    #[serde(default)]
    pub(super) requests: Vec<String>,
    revisions: Vec<Revision>,
}

#[derive(Serialize, Deserialize)]
struct Revision {
    number: u64,
    author: String,
    snapshot: Snapshot,
}

fn digest(bytes: &[u8]) -> String {
    super::super::files::digest(bytes)
}
