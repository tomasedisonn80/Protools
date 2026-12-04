//! Switch between note-preserving grain playback and the same timing printed to a source file.
use super::{Segment, Warp, basis, current_warp, processor_limits, save_rendered, store, transfer_segments};
use crate::{
    Engine, Result,
    cmd::{bad, str_param, tracks_required},
    io,
};
use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_model::{
    Clip, ClipContent, FileFormat, Session, TrackId, TrackKind,
    elastic_playback::{self, PlaybackPlan, SegmentPlan},
};
use soundcraft_time::Samples;

const MODE: &str = "track.elastic_render_mode";

pub(in crate::cmd) fn set(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, MODE, p)?;
    let realtime = match str_param(p, "mode") {
        Some("realtime") => true,
        Some("rendered") => false,
        _ => return Err(bad(MODE, "choose Real-Time or Rendered Elastic processing")),
    };
    let session = e.session_mut();
    for track in tracks {
        switch(session, track, realtime, MODE)?;
    }
    Ok(json!({"mode": if realtime { "realtime" } else { "rendered" }}))
}

pub(in crate::cmd) fn switch(s: &mut Session, id: TrackId, realtime: bool, command: &str) -> Result<()> {
    let track = s.track(id).ok_or_else(|| bad(command, "choose an Elastic audio track"))?;
    if track.kind != TrackKind::Audio || (realtime && track.elastic.as_deref() != Some("polyphonic")) {
        return Err(bad(command, "Real-Time Elastic processing uses the Polyphonic algorithm on audio tracks"));
    }
    if elastic_playback::realtime(s, id) == realtime {
        return Ok(());
    }
    let playlist_count = track.playlists.len();
    for index in 0..playlist_count {
        let mut clips = s.track(id).unwrap().playlists[index].clips.clone();
        for clip in &mut clips {
            if realtime && crate::edit::clip_needs_elastic_resolution(s, clip) {
                super::ensure_unlocked(clip, command)?;
                prepare_existing(s, clip, command)?;
            } else if !realtime && PlaybackPlan::for_clip(s, clip).is_some() {
                super::ensure_unlocked(clip, command)?;
                print(s, clip, command)?;
            }
        }
        s.track_mut(id).unwrap().playlists[index].clips = clips;
    }
    elastic_playback::set_realtime(&mut s.edit, id, realtime);
    Ok(())
}

pub(in crate::cmd) fn prepare_existing(s: &mut Session, clip: &mut Clip, command: &str) -> Result<()> {
    if let Some(warp) = current_warp(s, clip, command)? {
        return save_live(s, clip, warp, command);
    }
    let origin = basis(s, clip)?;
    clip.content = ClipContent::Audio { source: origin.id, offset: origin.offset };
    clip.stretch = clip.length as f64 / origin.length as f64;
    let segments = [Segment { source_start: 0, source_len: origin.length, target_len: clip.length }];
    store_plan(s, clip, &segments, command)?;
    super::super::clip::remember_warp_original(s, clip.id, origin.id, origin.offset, origin.length);
    s.edit.values.remove(&crate::edit::elastic_key(clip.id, "ratio"));
    Ok(())
}

/// A converted copy has new media samples. Rebuild plans from that document's sources and rate.
pub(crate) fn rebuild_for_rate(s: &mut Session) -> Result<()> {
    let tracks: Vec<_> = s.tracks.iter().filter(|track| elastic_playback::realtime(s, track.id)).map(|track| track.id).collect();
    for id in tracks {
        elastic_playback::set_realtime(&mut s.edit, id, false);
        switch(s, id, true, "session.save_copy")?;
    }
    Ok(())
}

pub(in crate::cmd) fn prepare_uniform(s: &mut Session, clip: &mut Clip, length: Samples, command: &str) -> Result<()> {
    let origin = basis(s, clip)?;
    clip.length = length;
    clip.stretch = length as f64 / origin.length as f64;
    clip.clamp_fades();
    let segments = [Segment { source_start: 0, source_len: origin.length, target_len: length }];
    store_plan(s, clip, &segments, command)?;
    super::super::clip::remember_warp_original(s, clip.id, origin.id, origin.offset, origin.length);
    s.edit.values.remove(&crate::edit::elastic_key(clip.id, "input_varispeed"));
    s.edit.values.remove(&crate::edit::elastic_key(clip.id, "ratio"));
    Ok(())
}

pub(super) fn save_live(s: &mut Session, clip: &mut Clip, mut warp: Warp, command: &str) -> Result<()> {
    let segments = transfer_segments(&warp, clip.start, "polyphonic", command)?;
    clip.content = ClipContent::Audio { source: warp.source.id, offset: warp.source.offset };
    clip.stretch = clip.length as f64 / warp.source.length as f64;
    warp.rendered = None;
    let encoded = super::encode(&warp, command)?;
    store_plan(s, clip, &segments, command)?;
    super::super::clip::clear_legacy_warp(s, clip.id);
    s.edit.values.remove(&format!("clip.len0.{}", clip.id.0));
    store(s, clip.id, encoded);
    s.edit.flags.insert(super::rendered_key(clip.id));
    Ok(())
}

pub(in crate::cmd) fn print(s: &mut Session, clip: &mut Clip, command: &str) -> Result<()> {
    let plan = PlaybackPlan::for_clip(s, clip).ok_or_else(|| bad(command, "the clip's Real-Time Warp recipe is unavailable"))?;
    let source = clip.source().and_then(|source| s.pool.get(source)).ok_or_else(|| bad(command, "the original Elastic audio is unavailable"))?;
    io::refuse_longer(s, command, &clip.name, "render Elastic audio", clip.length, io::render_limit(source.buffer.channels.len()))?;
    let channels = source
        .buffer
        .channels
        .iter()
        .map(|source| {
            let mut reader = plan.reader();
            (0..clip.length).map(|at| reader.frame(at).map_or(0.0, |frame| frame.read(source))).collect()
        })
        .collect();
    let audio = AudioBuffer { sample_rate: s.sample_rate.hz(), channels };
    if let Some(warp) = current_warp(s, clip, command)? {
        save_rendered(s, clip, warp, audio, command)?;
    } else {
        let source = io::add_source(s, &format!("{}-Warp", clip.name), audio, None, FileFormat::Wav);
        s.edit.values.insert(crate::edit::elastic_key(clip.id, "ratio"), clip.stretch);
        clip.content = ClipContent::Audio { source, offset: 0 };
        clip.stretch = 1.0;
        elastic_playback::clear(&mut s.edit, clip.id);
    }
    Ok(())
}

fn store_plan(s: &mut Session, clip: &Clip, segments: &[Segment], command: &str) -> Result<()> {
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(command, "choose an audio clip")) };
    let source = s.pool.get(source).ok_or_else(|| bad(command, "the original Elastic audio is unavailable"))?;
    let width = source.buffer.channels.len();
    let input_length = segments.iter().map(|segment| segment.source_len).sum::<Samples>();
    let limit = io::render_limit(width).min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES);
    io::refuse_longer(s, command, &clip.name, "prepare Real-Time Elastic audio", clip.length.max(input_length), limit)?;
    let (processor, minimum, maximum) = processor_limits(Some("polyphonic"));
    let rate = s.sample_rate.hz();
    let mut target = 0;
    let mut parts = Vec::with_capacity(segments.len());
    for segment in segments {
        let ratio = segment.target_len as f64 / segment.source_len as f64;
        if !(minimum..=maximum).contains(&ratio) {
            return Err(bad(command, format!("{processor} supports {minimum}–{maximum}×. The segment needs {ratio:.3}×")));
        }
        let start = offset.saturating_add(segment.source_start);
        let input = usize::try_from(start).map_err(|_| bad(command, "the Elastic source offset is invalid"))?;
        let end = input.saturating_add(segment.source_len as usize);
        let (hop, starts) = soundcraft_dsp::offline::wsola_read_plan(&source.buffer.channels, input..end, segment.target_len as usize, rate as f32);
        parts.push(SegmentPlan {
            output_start: target,
            output_length: segment.target_len as u32,
            input_start: segment.source_start as u32,
            input_length: segment.source_len as u32,
            hop,
            starts,
        });
        target += segment.target_len as u32;
    }
    let gain = super::super::clip_stretch_input::gain(s, clip.id);
    if !elastic_playback::store(s, clip, &parts, gain) {
        return Err(bad(command, "the clip is outside the Real-Time Elastic source limits"));
    }
    Ok(())
}
