//! Engine geometry and saved archive for a non-destructive integrated clip editor.
use serde::{Deserialize, Serialize};
use soundcraft_model::{ClipContent, ClipId, Session, SourceAudio, SourceId, b64};
use soundcraft_time::Samples;
use std::ops::Bound;
use std::sync::Arc;

const LIMIT: usize = 64 << 20;
const MAX_ID: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub source: SourceId,
    pub source_start: Samples,
    pub timeline_start: Samples,
    pub length: Samples,
    pub sample_rate: u32,
}

impl Placement {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub fn ara(self) -> soundcraft_clap_host::AraPlacement {
        let rate = f64::from(self.sample_rate);
        soundcraft_clap_host::AraPlacement {
            source_start: self.source_start as f64 / rate,
            timeline_start: self.timeline_start as f64 / rate,
            duration: self.length as f64 / rate,
        }
    }
}

pub struct Input {
    pub name: String,
    pub placement: Placement,
    pub audio: Arc<SourceAudio>,
}

pub fn input(s: &Session, clip: ClipId) -> Result<Input, &'static str> {
    let (_, clip) = s.find_clip(clip).ok_or("The linked clip no longer exists")?;
    let ClipContent::Audio { source, offset } = clip.content else { return Err("Integrated editing requires an audio clip") };
    let sample_rate = s.sample_rate.hz();
    if clip.stretch != 1.0 || soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, clip).is_some() {
        return Err("Integrated editing is unavailable for stretched or warped clips");
    }
    let audio = s.pool.get(source).ok_or("The linked audio source is offline")?;
    if !(1..=2).contains(&audio.buffer.num_channels()) || audio.buffer.sample_rate != sample_rate {
        return Err("Integrated editing requires mono or stereo audio at the session sample rate");
    }
    if offset < 0 || clip.length <= 0 || offset.saturating_add(clip.length) as u64 > audio.frames() as u64 {
        return Err("The clip bounds fall outside the linked audio");
    }
    Ok(Input {
        name: clip.name.clone(),
        placement: Placement { source, source_start: offset, timeline_start: clip.start, length: clip.length, sample_rate },
        audio: audio.clone(),
    })
}

pub fn source_identity(id: SourceId) -> String {
    format!("soundcraft-source-{}", id.0)
}

pub fn modification_identity(id: ClipId) -> String {
    format!("soundcraft-clip-{}", id.0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Archive {
    pub plugin: String,
    pub source: SourceId,
    pub factory_id: String,
    pub archive_id: String,
    pub data: String,
}

impl Archive {
    fn valid_ids(&self) -> bool {
        soundcraft_clap_host::parse_id(&self.plugin).is_some()
            && [&self.plugin, &self.factory_id, &self.archive_id].iter().all(|id| !id.is_empty() && id.len() <= MAX_ID && !id.contains('\0'))
    }

    pub fn bytes(&self) -> Option<Vec<u8>> {
        (self.data.len() <= LIMIT.div_ceil(3) * 4).then(|| b64::decode(&self.data)).flatten().filter(|bytes| bytes.len() <= LIMIT)
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub fn native(&self, clip: ClipId) -> Option<soundcraft_clap_host::AraArchive> {
        Some(soundcraft_clap_host::AraArchive {
            factory_id: self.factory_id.clone(),
            archive_id: self.archive_id.clone(),
            source_id: source_identity(self.source),
            modification_id: modification_identity(clip),
            bytes: self.bytes()?,
        })
    }
}

fn key(id: ClipId) -> String {
    format!("ara.clip.{}=", id.0)
}

fn entry<'a>(s: &'a Session, key: &str) -> Option<&'a str> {
    s.edit.flags.range::<str, _>((Bound::Included(key), Bound::Unbounded)).next()?.strip_prefix(key)
}

pub fn saved(s: &Session, clip: ClipId) -> Option<Archive> {
    let key = key(clip);
    let encoded = entry(s, &key)?;
    if encoded.len() > LIMIT.div_ceil(3) * 4 + 8 * MAX_ID {
        return None;
    }
    let a: Archive = serde_json::from_str(encoded).ok()?;
    (a.valid_ids() && s.find_clip(clip)?.1.source() == Some(a.source)).then_some(a)
}

pub(crate) fn store(s: &mut Session, clip: ClipId, archive: Archive) -> Result<(), &'static str> {
    if !archive.valid_ids() || archive.bytes().is_none() {
        return Err("The integrated editor archive is invalid or too large");
    }
    if input(s, clip)?.placement.source != archive.source {
        return Err("The integrated editor archive does not match the linked source");
    }
    if saved(s, clip).as_ref() == Some(&archive) {
        return Ok(());
    }
    let key = key(clip);
    let encoded = serde_json::to_string(&archive).map_err(|_| "The integrated editor archive could not be encoded")?;
    s.edit.flags.retain(|flag| !flag.starts_with(&key));
    s.edit.flags.insert(key + &encoded);
    Ok(())
}
