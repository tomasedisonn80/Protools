//! Source-backed pitch correction without changing a clip's timeline geometry.
use super::more_util::{set_text, text};
use super::{bad, clip_ids_param};
use crate::{Engine, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, FileFormat, Session, SourceId};

const COMMAND: &str = "clip.pitch_shift";

#[derive(Deserialize, Serialize)]
struct PitchCorrection {
    original: SourceId,
    rendered: SourceId,
    semitones: f64,
}

fn key(clip: &Clip) -> String {
    format!("clip.pitch_correction.{}", clip.id.0)
}

fn correction(s: &Session, clip: &Clip) -> Option<PitchCorrection> {
    let stored: PitchCorrection = serde_json::from_str(&text(&s.edit, &key(clip))?).ok()?;
    (clip.source() == Some(stored.rendered) && stored.semitones.is_finite()).then_some(stored)
}

pub(crate) fn pitch_correction_original(s: &Session, clip: &Clip) -> Option<SourceId> {
    correction(s, clip).map(|state| state.original)
}

fn selected_audio<'a>(e: &'a Engine, params: &Value) -> Option<&'a Clip> {
    clip_ids_param(e, params).into_iter().filter_map(|id| e.session().find_clip(id).map(|(_, clip)| clip)).find(|clip| clip.is_audio())
}

pub(super) fn can_shift(e: &Engine) -> std::result::Result<(), String> {
    let clip = selected_audio(e, &Value::Null).ok_or_else(|| "Select an audio clip".to_owned())?;
    if clip.edit_locked {
        return Err("The clip is edit-locked".to_owned());
    }
    Ok(())
}

/// The initial value for the Pitch Shift dialog's selected clip.
pub fn selected_pitch_shift(e: &Engine) -> Option<f64> {
    let clip = selected_audio(e, &Value::Null)?;
    Some(correction(e.session(), clip).map_or(0.0, |state| state.semitones))
}

pub(super) fn set(e: &mut Engine, p: &Value) -> Result<Value> {
    let semitones = p
        .get("semitones")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (-24.0..=24.0).contains(v))
        .ok_or_else(|| bad(COMMAND, "`semitones` must be between -24 and 24"))?;
    let clip = selected_audio(e, p).cloned().ok_or_else(|| bad(COMMAND, "select an audio clip"))?;
    if clip.edit_locked {
        return Err(bad(COMMAND, "the clip is edit-locked"));
    }
    let current = correction(e.session(), &clip);
    if current.as_ref().map_or(0.0, |state| state.semitones) == semitones {
        return Ok(json!({"clip": clip.id, "semitones": semitones}));
    }
    let s = e.session_mut();
    if semitones == 0.0 {
        restore(s, &clip)?;
    } else {
        apply(s, &clip, current, semitones)?;
    }
    Ok(json!({"clip": clip.id, "semitones": semitones}))
}

fn apply(s: &mut Session, clip: &Clip, current: Option<PitchCorrection>, semitones: f64) -> Result<()> {
    let original = current.map(|current| current.original).or_else(|| clip.source()).ok_or_else(|| bad(COMMAND, "select an audio clip"))?;
    let audio = s.pool.get(original).ok_or_else(|| bad(COMMAND, "the original audio is offline"))?;
    let channels = audio.buffer.channels.len().max(1);
    let factor = 2f64.powf(semitones / 12.0).max(1.0);
    let intermediate = (audio.frames() as f64 * factor).ceil() as i64;
    let limit = crate::io::render_limit(channels).min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES);
    crate::io::refuse_longer(s, COMMAND, &clip.name, "pitch shift", intermediate, limit)?;
    let rate = audio.buffer.sample_rate;
    // Render the underlying source so trims still have the same handles after correction.
    let channels = soundcraft_dsp::offline::pitch_shift(&audio.buffer.channels, semitones as f32, rate as f32);
    let rendered =
        crate::io::add_source(s, &format!("{}-Pitch", clip.name), craft_audio::AudioBuffer { sample_rate: rate, channels }, None, FileFormat::Wav);
    update_source(s, clip, rendered)?;
    let stored = serde_json::to_string(&PitchCorrection { original, rendered, semitones }).map_err(|error| bad(COMMAND, error.to_string()))?;
    set_text(&mut s.edit, &key(clip), Some(&stored));
    Ok(())
}

pub(super) fn restore(s: &mut Session, clip: &Clip) -> Result<bool> {
    let Some(stored) = correction(s, clip) else { return Ok(false) };
    if clip.edit_locked {
        return Err(bad(COMMAND, "the clip is edit-locked"));
    }
    if s.source(stored.original).is_none() {
        return Err(bad(COMMAND, "the original source is no longer in the session"));
    }
    update_source(s, clip, stored.original)?;
    set_text(&mut s.edit, &key(clip), None);
    Ok(true)
}

fn update_source(s: &mut Session, clip: &Clip, source: SourceId) -> Result<()> {
    let current = s.find_clip_mut(clip.id).ok_or_else(|| bad(COMMAND, "clip no longer exists"))?;
    current.content = ClipContent::Audio { source, offset: clip.source_offset() };
    Ok(())
}
