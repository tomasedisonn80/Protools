use super::{
    AudioBuffer, Clip, ClipId, ClipScope, Engine, Range, Result, Session, TransportRequest, Value, bad, clip_scope_ids, json, occurrences,
    process_with_budget, range_param, reverse_effect, stereo_pair, str_param, tracks_param,
};
use crate::OfflinePreview;
use soundcraft_model::{ChannelFormat, TrackId};
use std::collections::HashSet;
use std::sync::Arc;

const COMMAND: &str = "audiosuite.preview";
const BYPASS: &str = "audiosuite.preview_bypass";
/// Protect the temporary render and preview stereo buffers independently of the Render limit.
const MAX_AUDITION_SAMPLES: usize = 1 << 24;
const AUDITION_SECONDS: u32 = 30;

pub(super) fn bypass(e: &mut Engine, params: &Value) -> Result<Value> {
    let bypass = params["value"].as_bool().ok_or_else(|| bad(BYPASS, "`value` must be a boolean"))?;
    e.transport_requests.push(TransportRequest::OfflinePreviewBypass(bypass));
    Ok(json!({"queued": true, "bypass": bypass}))
}

pub(super) fn start(e: &mut Engine, params: &Value) -> Result<Value> {
    let mut preview_params = params.as_object().cloned().ok_or_else(|| bad(COMMAND, "expected processing options"))?;
    let bypass = match preview_params.remove("bypass") {
        Some(value) => value.as_bool().ok_or_else(|| bad(COMMAND, "`bypass` must be a boolean"))?,
        None => false,
    };
    preview_params.insert("use_in_playlist".into(), Value::Bool(true));
    if stereo_pair::requested(params)? {
        return audition_pair(e, &Value::Object(preview_params), bypass);
    }
    let (input_clips, selection) = inputs(e, params)?;
    let mut preview = unlocked_preview(e.session());
    let rendered = process_with_budget(&mut preview, &Value::Object(preview_params), MAX_AUDITION_SAMPLES)?;
    let output_clips = if occurrences::requested(params)? {
        input_clips.clone()
    } else if let Some(new) = rendered["clips"].as_array() {
        new.iter().filter_map(|id| id.as_u64().map(ClipId)).collect()
    } else {
        input_clips.iter().copied().filter(|id| source_id(preview.session(), *id) != source_id(e.session(), *id)).collect()
    };
    let mut dry_snapshot = e.session().clone();
    let original = Focus::new(&mut dry_snapshot, &input_clips);
    let processed = Focus::new(preview.session_mut(), &output_clips);
    let output = processed.span.ok_or_else(|| bad(COMMAND, "Select audio to audition."))?;
    let span = selection.or_else(|| original.span.map(|input| union(input, output))).unwrap_or(output);
    let sample_rate = e.session().sample_rate.hz();
    let max_width = original.width().max(processed.width()).max(2);
    let max_frames = (sample_rate.saturating_mul(AUDITION_SECONDS) as usize).min(MAX_AUDITION_SAMPLES / max_width);
    let frames = (span.len() as usize).min(max_frames);
    if frames == 0 {
        return Err(bad(COMMAND, "The audition has no audio."));
    }
    let range = Range::new(span.start, span.start.saturating_add(frames as i64));
    let dry = original.listen(&dry_snapshot, range, frames);
    let processed = processed.listen(preview.session(), range, frames);
    queue_audio(e, dry, processed, bypass)
}

fn unlocked_preview(s: &Session) -> Engine {
    let mut snapshot = s.clone();
    // Place the result temporarily to preserve the same edits heard after Render.
    for track in &mut snapshot.tracks {
        if let Some(playlist) = track.playlist_mut() {
            for clip in &mut playlist.clips {
                clip.edit_locked = false;
                clip.time_locked = false;
            }
        }
    }
    Engine::new(snapshot)
}

fn audition_pair(e: &mut Engine, params: &Value, bypass: bool) -> Result<Value> {
    let pair = stereo_pair::Pair::selection(e, params)?;
    let mut preview = unlocked_preview(e.session());
    process_with_budget(&mut preview, params, MAX_AUDITION_SAMPLES)?;
    let limit = e.session().sample_rate.hz().saturating_mul(AUDITION_SECONDS) as i64;
    let range = Range::new(pair.range.start, pair.range.end.min(pair.range.start.saturating_add(limit)));
    let dry = pair.capture(e.session(), range);
    let processed = pair.capture(preview.session(), range);
    queue_audio(e, dry, processed, bypass)
}

fn queue_audio(e: &mut Engine, dry: AudioBuffer, processed: AudioBuffer, bypass: bool) -> Result<Value> {
    let frames = processed.frames();
    let audition = soundcraft_model::io_paths::audition_output_name(&e.session().edit).and_then(|name| {
        e.session()
            .outputs
            .iter()
            .find(|output| output.name.eq_ignore_ascii_case(name))
            .map(|output| (output.first_channel, output.format.channels() as u16))
    });
    e.transport_requests.push(TransportRequest::OfflinePreview(Arc::new(OfflinePreview { dry, processed, bypass, audition })));
    Ok(
        json!({"queued": true, "frames": frames, "bypass": bypass, "audition": audition.map(|(first, channels)| json!({"first_channel": first, "channels": channels})).unwrap_or(Value::Null)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, OutputPath};

    #[test]
    fn a_generated_asset_is_auditioned_through_the_dedicated_output() {
        let mut e = Engine::default();
        let track = e.session_mut().add_track(soundcraft_model::TrackKind::Audio, ChannelFormat::Mono, Some("Generated tone"));
        e.session_mut().outputs.push(OutputPath { name: "Cue".into(), first_channel: 2, format: ChannelFormat::Mono });
        soundcraft_model::io_paths::set_audition_output(&mut e.session_mut().edit, Some("Cue"));
        e.execute("edit.select", &json!({"tracks":[track.0],"start":0,"end":4_800})).unwrap();
        let report = e.execute("audiosuite.preview", &json!({"process":"signal_generator","params":{"freq":440.0}})).unwrap();
        assert_eq!(report["audition"], json!({"first_channel":2,"channels":1}), "the generated preview is sent to the cue path");
        let Some(TransportRequest::OfflinePreview(preview)) = e.transport_requests.last() else { panic!("the audition was queued") };
        assert_eq!(preview.audition, Some((2, 1)));
        assert_eq!(preview.processed.frames(), 4_800);
        assert!(
            preview.processed.channels.iter().flatten().any(|sample| sample.abs() > 1e-4),
            "the generated tone carries audible PCM to the audition"
        );
    }

    #[test]
    fn a_queued_audition_carries_the_dedicated_output_pair() {
        let mut e = Engine::default();
        e.session_mut().outputs.push(OutputPath { name: "Cue".into(), first_channel: 2, format: ChannelFormat::Mono });
        soundcraft_model::io_paths::set_audition_output(&mut e.session_mut().edit, Some("Cue"));
        let buffer = || AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 32], vec![-0.25; 32]] };
        let report = queue_audio(&mut e, buffer(), buffer(), false).unwrap();
        assert_eq!(report["audition"], json!({"first_channel":2,"channels":1}));
        let Some(TransportRequest::OfflinePreview(preview)) = e.transport_requests.last() else { panic!("the audition was queued") };
        assert_eq!(preview.audition, Some((2, 1)), "playback receives the dedicated path, not the main output");
    }
}

fn source_id(s: &Session, id: ClipId) -> Option<soundcraft_model::SourceId> {
    s.find_clip(id).and_then(|(_, clip)| clip.source())
}

fn inputs(e: &Engine, params: &Value) -> Result<(HashSet<ClipId>, Option<Range>)> {
    if occurrences::requested(params)? {
        return Ok((occurrences::audition_ids(e, params)?, None));
    }
    let name = str_param(params, "process").or_else(|| str_param(params, "plugin")).unwrap_or_default();
    let generator = soundcraft_dsp::is_generator(name);
    let scope = ClipScope::from_options(e, params, name, reverse_effect(params, name)?)?;
    let s = e.session();
    let missing = |clip: &Clip| clip.source().is_some_and(|source| s.pool.get(source).is_none_or(|audio| audio.frames() == 0));
    let range = if params["continuous"].as_bool() == Some(true) || (generator && params.get("clip").is_none() && params.get("clips").is_none()) {
        let range = range_param(e, COMMAND, params)?;
        (!range.is_empty()).then_some(range)
    } else {
        None
    };
    let clips = if let Some(range) = range {
        tracks_param(e, COMMAND, params)?
            .into_iter()
            .filter_map(|id| s.track(id))
            .flat_map(|track| track.clips())
            .filter(|clip| clip.is_audio() && range.overlaps(&clip.range()))
            .collect::<Vec<_>>()
    } else {
        clip_scope_ids(e, params, scope)?.into_iter().filter_map(|id| s.find_clip(id).map(|(_, clip)| clip)).filter(|clip| clip.is_audio()).collect()
    };
    if !generator && clips.iter().any(|clip| missing(clip)) {
        return Err(bad(COMMAND, "Audio sources must be online to audition an offline effect."));
    }
    Ok((clips.iter().map(|clip| clip.id).collect(), range))
}

fn union(a: Range, b: Range) -> Range {
    Range::new(a.start.min(b.start), a.end.max(b.end))
}

#[derive(Default)]
struct Focus {
    tracks: Vec<(TrackId, ChannelFormat)>,
    span: Option<Range>,
}

impl Focus {
    fn new(s: &mut Session, targets: &HashSet<ClipId>) -> Self {
        let mut focused = Self::default();
        for track in &mut s.tracks {
            let id = track.id;
            let format = track.format;
            let Some(playlist) = track.playlist_mut() else { continue };
            playlist.clips.retain(|clip| clip.is_audio() && targets.contains(&clip.id));
            if playlist.clips.is_empty() {
                continue;
            }
            for clip in &playlist.clips {
                focused.span = Some(focused.span.map_or(clip.range(), |span| union(span, clip.range())));
            }
            focused.tracks.push((id, format));
        }
        focused
    }

    fn width(&self) -> usize {
        self.tracks.iter().map(|(_, format)| format.channels()).max().unwrap_or(0)
    }

    fn listen(&self, s: &Session, range: Range, frames: usize) -> AudioBuffer {
        let mut channels = vec![vec![0.0; frames]; 2];
        for &(track, format) in &self.tracks {
            let audio = soundcraft_mix::render_clips(s, track, range);
            let audio = soundcraft_mix::fold_down_stereo(format, &audio);
            for (index, out) in channels.iter_mut().enumerate() {
                if let Some(input) = audio.get(index).or_else(|| audio.first()) {
                    let gain = if audio.len() == 1 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                    for (out, input) in out.iter_mut().zip(input) {
                        *out += input * gain;
                    }
                }
            }
        }
        AudioBuffer { sample_rate: s.sample_rate.hz(), channels }
    }
}
