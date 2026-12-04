//! Saved clip input attenuation for Elastic processing. Playback gain remains in the clip mixer.

use super::bad;
use crate::{Result, edit::elastic_key, io};
use craft_audio::AudioBuffer;
use serde_json::Value;
use soundcraft_model::{Clip, ClipContent, ClipId, FileFormat, Session, TrackId};
use soundcraft_time::{Samples, to_samples};

pub const MIN_ELASTIC_INPUT_DB: f64 = -60.0;

pub fn elastic_input_db(s: &Session, id: ClipId) -> f64 {
    let db = s.edit.value(&elastic_key(id, "input_db"), 0.0);
    if db.is_finite() { db.clamp(MIN_ELASTIC_INPUT_DB, 0.0) } else { 0.0 }
}

pub(super) fn param(p: &Value, command: &str) -> Result<Option<f64>> {
    let Some(value) = p.get("input_db") else { return Ok(None) };
    let db = value
        .as_f64()
        .filter(|db| (MIN_ELASTIC_INPUT_DB..=0.0).contains(db))
        .ok_or_else(|| bad(command, format!("Elastic input attenuation must be between {MIN_ELASTIC_INPUT_DB} and 0 dB")))?;
    Ok(Some(db))
}

pub(super) fn store(s: &mut Session, id: ClipId, db: f64) {
    let key = elastic_key(id, "input_db");
    if db == 0.0 {
        s.edit.values.remove(&key);
    } else {
        s.edit.values.insert(key, db);
    }
}

pub(super) fn gain(s: &Session, id: ClipId) -> f32 {
    soundcraft_dsp::db_to_gain(elastic_input_db(s, id) as f32)
}

pub(super) fn is_attenuated_varispeed(s: &Session, id: ClipId) -> bool {
    s.edit.values.contains_key(&elastic_key(id, "input_varispeed"))
}

/// The existing uniform varispeed edit keeps the clip footprint. Materialize the gain at the
/// resampler input so clip gain, fades, and all downstream controls remain editable.
pub(super) fn render_varispeed(s: &mut Session, track: TrackId, mut base: Clip, ratio: f64, command: &str) -> Result<bool> {
    let id = base.id;
    let (start_source, start_offset, original_length) = match super::clip::legacy_warp_original(s, id) {
        Some(original) => original,
        None => {
            let ClipContent::Audio { source, offset } = base.content else { return Ok(false) };
            let original_length = to_samples(s.edit.value(&format!("clip.len0.{}", id.0), base.length as f64)).max(1);
            (source, offset, original_length)
        }
    };
    let input_gain = gain(s, id);
    if input_gain == 1.0 {
        super::clip::clear_legacy_warp(s, id);
        base.content = ClipContent::Audio { source: start_source, offset: start_offset };
        base.stretch = ratio;
        super::clip_warp::replace(s, track, base);
        return Ok(false);
    }

    let audio = s.pool.get(start_source).ok_or_else(|| bad(command, "the original clip audio is unavailable"))?;
    let read_len = to_samples((base.length as f64 / ratio).ceil()).saturating_add(1).max(1);
    let limit = io::render_limit(audio.buffer.channels.len());
    io::refuse_longer(s, command, &base.name, "stretch", base.length.max(read_len), limit)?;
    let channels = varispeed(&audio.buffer.channels, &base, start_offset, read_len, input_gain, ratio);
    let pcm = AudioBuffer { sample_rate: s.sample_rate.hz(), channels };
    let rendered = io::add_source(s, &format!("{}-Elastic Input", base.name), pcm, None, FileFormat::Wav);
    super::clip::remember_warp_original(s, id, start_source, start_offset, original_length);
    s.edit.values.insert(elastic_key(id, "ratio"), ratio);
    s.edit.values.insert(elastic_key(id, "input_varispeed"), 1.0);
    base.content = ClipContent::Audio { source: rendered, offset: 0 };
    base.stretch = 1.0;
    super::clip_warp::replace(s, track, base);
    Ok(true)
}

pub(super) fn varispeed(
    channels: &[Vec<f32>],
    base: &Clip,
    original_offset: Samples,
    read_len: Samples,
    input_gain: f32,
    ratio: f64,
) -> Vec<Vec<f32>> {
    let mut original = base.clone();
    original.stretch = 1.0;
    let mut resampled = base.clone();
    resampled.stretch = ratio;
    channels
        .iter()
        .map(|channel| {
            let input: Vec<_> =
                soundcraft_mix::render_clip_source_span(channel, &original, original_offset, 0..read_len).map(|sample| sample * input_gain).collect();
            soundcraft_mix::render_clip_source_channel(&input, &resampled, 0)
        })
        .collect()
}
