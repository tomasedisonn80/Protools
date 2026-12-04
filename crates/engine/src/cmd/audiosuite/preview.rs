use super::{
    AudioBuffer, Clip, ClipId, Engine, Range, Result, Session, TransportRequest, Value, bad, clip_ids_param, json, process_with_budget, range_param,
    str_param, tracks_param,
};
use std::collections::HashSet;
use std::sync::Arc;

const COMMAND: &str = "audiosuite.preview";
/// Protect the temporary render and preview stereo buffers independently of the Render limit.
const MAX_AUDITION_SAMPLES: usize = 1 << 24;
const AUDITION_SECONDS: u32 = 30;

pub(super) fn start(e: &mut Engine, params: &Value) -> Result<Value> {
    let mut preview_params = params.as_object().cloned().ok_or_else(|| bad(COMMAND, "expected processing options"))?;
    preview_params.insert("use_in_playlist".into(), Value::Bool(true));
    let mut targets = clip_ids_param(e, params).into_iter().collect::<HashSet<_>>();
    require_online_sources(e, params, &targets)?;
    let mut snapshot = e.session().clone();
    // Render onto a private timeline so audition hears the same fades, retained gain and
    // handles as a placed result. Edit protection only applies to the user's timeline.
    for track in &mut snapshot.tracks {
        if let Some(playlist) = track.playlist_mut() {
            for clip in &mut playlist.clips {
                clip.edit_locked = false;
                clip.time_locked = false;
            }
        }
    }
    let mut preview = Engine::new(snapshot);
    let rendered = process_with_budget(&mut preview, &Value::Object(preview_params), MAX_AUDITION_SAMPLES)?;
    if let Some(new) = rendered["clips"].as_array() {
        targets = new.iter().filter_map(|id| id.as_u64().map(ClipId)).collect();
    } else {
        targets.retain(|id| {
            preview.session().find_clip(*id).and_then(|(_, clip)| clip.source()) != e.session().find_clip(*id).and_then(|(_, clip)| clip.source())
        });
    }
    let audio = isolate_and_listen(preview.session_mut(), &targets)?;
    let frames = audio.frames();
    e.transport_requests.push(TransportRequest::OfflinePreview(Arc::new(audio)));
    Ok(json!({"queued": true, "frames": frames}))
}

fn require_online_sources(e: &Engine, params: &Value, targets: &HashSet<ClipId>) -> Result<()> {
    let name = str_param(params, "process").or_else(|| str_param(params, "plugin")).unwrap_or_default();
    let s = e.session();
    let missing = |clip: &Clip| clip.source().is_some_and(|source| s.pool.get(source).is_none_or(|audio| audio.frames() == 0));
    let unavailable = if soundcraft_dsp::is_generator(name) {
        false
    } else if params["continuous"].as_bool() == Some(true) {
        let range = range_param(e, COMMAND, params)?;
        tracks_param(e, COMMAND, params)?
            .into_iter()
            .filter_map(|id| s.track(id))
            .flat_map(|track| track.clips())
            .any(|clip| range.overlaps(&clip.range()) && missing(clip))
    } else {
        targets.iter().filter_map(|id| s.find_clip(*id)).any(|(_, clip)| missing(clip))
    };
    if unavailable {
        return Err(bad(COMMAND, "Audio sources must be online to audition an offline effect."));
    }
    Ok(())
}

fn isolate_and_listen(s: &mut Session, targets: &HashSet<ClipId>) -> Result<AudioBuffer> {
    let mut tracks = Vec::new();
    let mut span = None::<Range>;
    for track in &mut s.tracks {
        let id = track.id;
        let format = track.format;
        let Some(playlist) = track.playlist_mut() else { continue };
        playlist.clips.retain(|clip| clip.is_audio() && targets.contains(&clip.id));
        if playlist.clips.is_empty() {
            continue;
        }
        for clip in &playlist.clips {
            let range = clip.range();
            span = Some(span.map_or(range, |span| Range::new(span.start.min(range.start), span.end.max(range.end))));
        }
        tracks.push((id, format));
    }
    let span = span.ok_or_else(|| bad(COMMAND, "Select audio to audition."))?;
    let sample_rate = s.sample_rate.hz();
    let width = tracks.iter().map(|(_, format)| format.channels()).max().unwrap_or(2).max(2);
    let max_frames = (sample_rate.saturating_mul(AUDITION_SECONDS) as usize).min(MAX_AUDITION_SAMPLES / width);
    let frames = (span.len() as usize).min(max_frames);
    if frames == 0 {
        return Err(bad(COMMAND, "The audition has no audio."));
    }
    let range = Range::new(span.start, span.start.saturating_add(frames as i64));
    let mut channels = vec![vec![0.0; frames]; 2];
    for (track, format) in tracks {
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
    Ok(AudioBuffer { sample_rate, channels })
}
