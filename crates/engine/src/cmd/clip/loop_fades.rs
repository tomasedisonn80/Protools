use crate::{Result, cmd::bad};
use serde_json::Value;
use soundcraft_model::{Clip, ClipContent, FadeShape, FileFormat, Session, SourceId};
use soundcraft_time::Samples;

const COMMAND: &str = "clip.loop";

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct Settings {
    frames: Samples,
    shape: FadeShape,
}

#[derive(Default)]
pub(super) struct Sources {
    full: Option<SourceId>,
    last: Option<SourceId>,
}

impl Settings {
    pub(super) fn convert_copy_rate(&mut self, scale: crate::io::copy_rate::CopyRate) -> Result<()> {
        self.frames = scale.at(self.frames)?;
        Ok(())
    }

    pub(super) fn parse(s: &Session, p: &Value) -> Result<Option<Self>> {
        let Some(value) = p.get("crossfade_ms") else { return Ok(None) };
        let ms = value.as_f64().filter(|ms| (0.1..=1000.0).contains(ms)).ok_or_else(|| bad(COMMAND, "crossfade_ms must be 0.1–1000"))?;
        let shape = match p.get("crossfade_shape") {
            Some(value) => value.as_str().and_then(FadeShape::from_id).ok_or_else(|| bad(COMMAND, "unknown crossfade shape"))?,
            None => FadeShape::EqualPower,
        };
        Ok(Some(Self { frames: s.sample_rate.samples(ms * 0.001), shape }))
    }

    pub(super) fn sources(self, s: &mut Session, clip: &Clip, repeats: Samples, last: Samples) -> Result<Sources> {
        let full_len = self.frames.min(clip.length);
        let last_len = self.frames.min(last);
        let full = if repeats > 1 { self.render(s, clip, full_len)? } else { None };
        let last = if repeats > 1 && last_len == full_len { full } else { self.render(s, clip, last_len)? };
        Ok(Sources { full, last })
    }

    fn render(self, s: &mut Session, clip: &Clip, frames: Samples) -> Result<Option<SourceId>> {
        let Some(source) = clip.source().filter(|_| clip.is_audio()) else { return Ok(None) };
        let Some(audio) = s.pool.get(source) else { return Ok(None) };
        let stretch = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
        let Ok(head) = usize::try_from(clip.source_offset()) else { return Ok(None) };
        let tail = head as f64 + (clip.length - 1) as f64 / stretch;
        if frames < 2 || tail >= audio.frames() as f64 || head >= audio.frames() {
            return Ok(None);
        }
        let fade_samples = ((frames - 1) as f64 / stretch).ceil() as usize;
        let fade_samples = fade_samples.min(audio.frames() - head - 1);
        if fade_samples == 0 {
            return Ok(None);
        }
        crate::io::refuse_longer(
            s,
            COMMAND,
            &clip.name,
            "crossfade",
            audio.frames() as Samples,
            crate::io::render_limit(audio.buffer.channels.len()),
        )?;
        let rate = audio.buffer.sample_rate;
        let channels = audio.buffer.channels.iter().map(|channel| self.blend(channel, head, tail, fade_samples)).collect();
        let rendered =
            crate::io::add_source(s, &format!("{}-Loop", clip.name), craft_audio::AudioBuffer { sample_rate: rate, channels }, None, FileFormat::Wav);
        super::super::more_util::set_text(&mut s.edit, &key(rendered), Some(&source.0.to_string()));
        Ok(Some(rendered))
    }

    fn blend(self, source: &[f32], head: usize, tail: f64, fade_samples: usize) -> Vec<f32> {
        let mut out = source.to_vec();
        // The first sample repeats the outgoing endpoint. Continue into the available
        // tail handle, holding its last sample when the source ends.
        let end = source.len().saturating_sub(1);
        for (index, sample) in out.iter_mut().skip(head).take(fade_samples).enumerate() {
            let at = (tail + index as f64).min(end as f64);
            let left = at.floor() as usize;
            let outgoing = source[left] + (source[(left + 1).min(end)] - source[left]) * (at - left as f64) as f32;
            let progress = index as f32 / fade_samples as f32;
            *sample = outgoing * self.shape.gain(1.0 - progress) + *sample * self.shape.gain(progress);
        }
        out
    }
}

impl Sources {
    pub(super) fn apply(&self, clip: &mut Clip, last: bool) {
        if let Some(source) = if last { self.last } else { self.full } {
            clip.content = ClipContent::Audio { source, offset: clip.source_offset() };
        }
    }
}

fn key(source: SourceId) -> String {
    format!("clip.loop_crossfade.{}", source.0)
}

pub(crate) fn loop_fade_original(s: &Session, faded: SourceId) -> Option<SourceId> {
    super::super::more_util::text(&s.edit, &key(faded)).and_then(|source| source.parse::<u64>().ok()).map(SourceId)
}

/// Needed for a truncated first repetition, where it no longer has the same source ID.
pub(in crate::cmd) fn is_faded_copy(s: &Session, full: &Clip, short: &Clip) -> bool {
    let (Some(original), Some(faded)) = (full.source(), short.source()) else { return false };
    full.source_offset() == short.source_offset() && loop_fade_original(s, faded) == Some(original)
}
