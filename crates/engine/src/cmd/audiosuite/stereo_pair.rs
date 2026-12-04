use super::{
    AudioBuffer, Clip, ClipScope, Engine, FileFormat, Range, Result, Session, TrackId, TrackKind, Value, bad, json, range_param, tracks_param,
};
use soundcraft_model::ChannelFormat;

const COMMAND: &str = "audiosuite.process";

pub(super) fn requested(params: &Value) -> Result<bool> {
    params.get("stereo_pair").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(COMMAND, "stereo_pair must be a boolean")))
}

pub(super) fn validate_options(params: &Value, process: &str, scope: ClipScope, continuous: bool) -> Result<()> {
    if !super::audio_process_supports_handles(process) || scope != ClipScope::Handles(0) || continuous {
        return Err(bad(COMMAND, "a stereo pair requires a length-preserving effect with only an edit range"));
    }
    if params.get("clip").is_some() || params.get("clips").is_some() {
        return Err(bad(COMMAND, "choose two mono tracks and an edit range for stereo processing"));
    }
    Ok(())
}

/// Display order supplies left and right in the desktop. Explicit command tracks keep their order.
#[derive(Clone, Copy)]
pub(super) struct Pair {
    pub range: Range,
    tracks: [TrackId; 2],
}

impl Pair {
    pub fn selection(e: &Engine, params: &Value) -> Result<Self> {
        let range = range_param(e, COMMAND, params)?;
        if range.start < 0 || range.is_empty() {
            return Err(bad(COMMAND, "select an audio range for the stereo pair"));
        }
        let tracks = tracks_param(e, COMMAND, params)?;
        let &[left, right] = tracks.as_slice() else { return Err(bad(COMMAND, "choose exactly two mono audio tracks")) };
        let s = e.session();
        for track in [left, right] {
            if s.track(track).is_none_or(|track| track.kind != TrackKind::Audio || track.format != ChannelFormat::Mono) {
                return Err(bad(COMMAND, "choose exactly two mono audio tracks"));
            }
        }
        Ok(Self { range, tracks: [left, right] })
    }

    pub fn capture(self, s: &Session, range: Range) -> AudioBuffer {
        let channels = self.tracks.iter().flat_map(|track| soundcraft_mix::render_clips(s, *track, range)).collect();
        AudioBuffer { sample_rate: s.sample_rate.hz(), channels }
    }

    fn validate_input(self, s: &Session, replace: bool) -> Result<()> {
        let mut any_audio = false;
        for track in self.tracks.iter().filter_map(|id| s.track(*id)) {
            if replace && (track.frozen || crate::edit::holds_locked(s, track.id, self.range)) {
                return Err(bad(COMMAND, "unfreeze or unlock the recordings in the stereo pair first"));
            }
            for clip in track.clips().iter().filter(|clip| clip.is_audio() && !clip.muted && clip.range().overlaps(&self.range)) {
                any_audio = true;
                if clip.source().and_then(|source| s.pool.get(source)).is_none_or(|audio| audio.frames() == 0) {
                    return Err(bad(COMMAND, format!("the source for `{}` must be online", clip.name)));
                }
            }
        }
        if !any_audio {
            return Err(bad(COMMAND, "the selection must contain audio on at least one of the two tracks"));
        }
        Ok(())
    }

    pub fn render(
        self,
        e: &mut Engine,
        process: &str,
        replace: bool,
        limit: usize,
        budget: usize,
        render: impl Fn(Vec<Vec<f32>>) -> Result<Vec<Vec<f32>>>,
    ) -> Result<Value> {
        let s = e.session();
        self.validate_input(s, replace)?;
        let limit = limit.min(crate::io::render_limit(2)).min(budget / 2);
        crate::io::refuse_longer(s, COMMAND, "Stereo pair", "process", self.range.len(), limit)?;
        let input = self.capture(s, self.range);
        let output = render(input.channels)?;
        let [left, right]: [Vec<f32>; 2] = output.try_into().map_err(|_| bad(COMMAND, "the effect must return a stereo pair"))?;
        if [left.len(), right.len()].into_iter().any(|frames| frames as i64 != self.range.len()) {
            return Err(bad(COMMAND, "stereo pair processing must preserve the selection length"));
        }

        let s = e.session_mut();
        let mut sources = Vec::with_capacity(2);
        let mut clips = Vec::new();
        for ((track, audio), side) in self.tracks.into_iter().zip([left, right]).zip(["L", "R"]) {
            let label = s.track(track).map_or("Mono", |track| track.name.as_str());
            let name = format!("{label}-{}-{side}", super::short(process));
            let buffer = AudioBuffer { sample_rate: input.sample_rate, channels: vec![audio] };
            let source = crate::io::add_source(s, &name, buffer, None, FileFormat::Wav);
            sources.push(source);
            if replace {
                let id = s.new_clip_id();
                crate::edit::place_clip(s, track, Clip::audio(id, name, source, 0, self.range.start, self.range.len()));
                clips.push(id);
            }
        }
        if replace {
            s.edit.selected_clips = s.edit.selected_clips.iter().copied().filter(|id| s.find_clip(*id).is_some()).collect();
        }
        Ok(json!({"processed": sources.len(), "process": process, "sources": sources, "clips": clips, "tracks": self.tracks}))
    }
}
