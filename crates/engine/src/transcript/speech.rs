//! Snapshot a bounded source span for local recognition. Recognition produces source-relative
//! times, which are projected back onto the clip before attaching ordinary undoable timed text.

use super::{MAX_TRANSCRIPT_INPUT, active_audio, prefix};
use serde::{Deserialize, Serialize};
use soundcraft_model::{ClipId, Session, SourceAudio, SourceId};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
#[path = "pocketsphinx.rs"]
mod pocketsphinx;
#[cfg(not(target_arch = "wasm32"))]
pub use pocketsphinx::recognize_local;

pub const ANALYSIS_RATE: u32 = 16_000;
pub const MAX_SECONDS: usize = 180;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelWord {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone)]
pub struct SpeechClip {
    pub clip: ClipId,
    source: SourceId,
    audio: Arc<SourceAudio>,
    sample_rate: u32,
    offset: usize,
    limit: usize,
    timeline_frames: i64,
    stretch: f64,
    prior_text: Option<String>,
}

pub fn available_channels(session: &Session, clip: ClipId) -> usize {
    active_audio(session, clip).and_then(|(_, clip)| session.pool.get(clip.source()?)).map_or(0, |audio| audio.buffer.channels.len())
}

impl SpeechClip {
    pub fn channel_count(&self) -> usize {
        self.audio.buffer.channels.len()
    }

    pub fn prepare(session: &Session, id: ClipId) -> Result<Self, String> {
        let language = session
            .edit
            .flags
            .range("transcription.language=".to_owned()..)
            .next()
            .and_then(|flag| flag.strip_prefix("transcription.language="))
            .unwrap_or("en");
        if !matches!(language.to_ascii_lowercase().as_str(), "en" | "en-us") {
            return Err("The installed local recognizer supports US English. Set the transcription language to en or en-US.".into());
        }
        let (_, clip) = active_audio(session, id).ok_or("Select one audio clip on an active playlist.")?;
        let source = clip.source().ok_or("The selected clip has no audio source.")?;
        let audio = session.pool.get(source).ok_or("The selected clip's media is offline.")?;
        let sample_rate = session.sample_rate.hz();
        let max = sample_rate as usize * MAX_SECONDS;
        let offset = usize::try_from(clip.source_offset()).map_err(|_| "The selected clip has an invalid source offset.")?;
        let wanted = clip.length as f64 * clip.stretch;
        if audio.buffer.sample_rate != sample_rate || !wanted.is_finite() || wanted <= 0.0 {
            return Err("The selected clip has an invalid audio span.".into());
        }
        if wanted.ceil() > max as f64 || clip.length > max as i64 {
            return Err("Transcribe a clip of at most three minutes at a time.".into());
        }
        let limit = offset.saturating_add(wanted.ceil() as usize).min(audio.buffer.frames());
        if offset >= limit || audio.buffer.channels.is_empty() {
            return Err("The selected clip has no available samples.".into());
        }
        let prior_text = stored(session, source).map(str::to_owned);
        Ok(Self {
            clip: id,
            source,
            audio: Arc::clone(audio),
            sample_rate,
            offset,
            limit,
            timeline_frames: clip.length,
            stretch: clip.stretch,
            prior_text,
        })
    }

    /// Placement may move during recognition. A source, trim or transcript edit must not be
    /// silently overwritten by the older request.
    pub fn still_current(&self, session: &Session) -> bool {
        active_audio(session, self.clip).is_some_and(|(_, clip)| {
            clip.source() == Some(self.source)
                && usize::try_from(clip.source_offset()).ok() == Some(self.offset)
                && clip.length == self.timeline_frames
                && clip.stretch == self.stretch
                && session.sample_rate.hz() == self.sample_rate
                && session.pool.get(self.source).is_some_and(|audio| Arc::ptr_eq(audio, &self.audio))
                && stored(session, self.source) == self.prior_text.as_deref()
        })
    }

    /// Analysis uses the unstretched source to retain pitch and enunciation. Model-relative
    /// timestamps are corrected for clip stretch when the timed text is created.
    pub fn pcm16k(&self) -> Vec<i16> {
        self.pcm_from(None)
    }

    /// Extract just the named source channel, in one-based recording order.
    pub fn pcm16k_channel(&self, channel: usize) -> Option<Vec<i16>> {
        let samples = self.audio.buffer.channels.get(channel.checked_sub(1)?)?;
        Some(self.pcm_from(Some(samples)))
    }

    fn pcm_from(&self, single: Option<&[f32]>) -> Vec<i16> {
        let channels = &self.audio.buffer.channels;
        pcm16k_from(channels, self.sample_rate, self.offset, self.limit, single)
    }

    pub fn timed_text(&self, words: &[ModelWord]) -> Result<(usize, String), String> {
        let (count, tsv) = self.timed_channel_text(words)?;
        if count == 0 { Err("No speech was recognized in the clip.".into()) } else { Ok((count, tsv)) }
    }

    pub fn timed_channel_text(&self, words: &[ModelWord]) -> Result<(usize, String), String> {
        use std::fmt::Write as _;
        let duration = (self.timeline_frames as f64 * 1000.0 / f64::from(self.sample_rate)).floor() as u64;
        let mut tsv = String::new();
        let mut count = 0;
        for word in words {
            let text = word.text.trim();
            if text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) || word.start_ms >= word.end_ms {
                return Err("The local recognizer returned invalid word timing or text.".into());
            }
            let start = (word.start_ms as f64 / self.stretch).floor() as u64;
            let end = ((word.end_ms as f64 / self.stretch).ceil() as u64).min(duration);
            if end > start {
                writeln!(tsv, "{start}\t{end}\t{text}").map_err(|error| error.to_string())?;
                if tsv.len() > MAX_TRANSCRIPT_INPUT {
                    return Err("The local transcript is too large. Transcribe a shorter clip.".into());
                }
                count += 1;
            }
        }
        Ok((count, tsv))
    }
}

pub(crate) fn pcm16k_from(channels: &[Vec<f32>], sample_rate: u32, offset: usize, limit: usize, single: Option<&[f32]>) -> Vec<i16> {
    use soundcraft_dsp::offline::{StreamingResample, resampled_len};
    let count = channels.len() as f32;
    let fixed_sample = |value: Option<&f32>| value.copied().filter(|v| v.is_finite()).unwrap_or(0.0);
    let read = |i| match single {
        Some(channel) => fixed_sample(channel.get(i)),
        None => channels.iter().map(|channel| fixed_sample(channel.get(i))).sum::<f32>() / count,
    };
    let quantize = |sample: f32| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
    let Some(mut resampler) = StreamingResample::new(sample_rate, ANALYSIS_RATE, 1) else {
        return (offset..limit).map(read).map(quantize).collect();
    };
    const BLOCK: usize = 4096;
    let mut pcm = Vec::with_capacity(resampled_len(limit - offset, sample_rate, ANALYSIS_RATE));
    let mut mono = [Vec::with_capacity(BLOCK)];
    for offset in (offset..limit).step_by(BLOCK) {
        mono[0].clear();
        mono[0].extend((offset..(offset + BLOCK).min(limit)).map(read));
        let output = resampler.push(&mono, mono[0].len());
        pcm.extend(output.into_iter().flatten().map(quantize));
    }
    pcm.extend(resampler.finish().into_iter().flatten().map(quantize));
    pcm
}

fn stored(session: &Session, source: SourceId) -> Option<&str> {
    let key = prefix(source);
    session.edit.flags.range(key.clone()..).next()?.strip_prefix(&key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

    #[test]
    fn source_snapshot_maps_stretched_word_times_and_refuses_a_stale_audio_span() {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Speech"));
        let source = crate::io::add_source(
            &mut s,
            "Speech",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 72_000]] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        let mut clip = Clip::audio(id, "Selected phrase", source, 4_800, 2400, 48_000);
        clip.stretch = 1.25;
        crate::edit::place_clip(&mut s, track, clip);
        let work = SpeechClip::prepare(&s, id).unwrap();
        assert_eq!(work.pcm16k().len(), 20_000);
        assert_eq!(work.timed_text(&[ModelWord { start_ms: 125, end_ms: 500, text: "phrase".into() }]).unwrap().1, "100\t400\tphrase\n");
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips[0].start += 1700;
        assert!(work.still_current(&s), "moving a clip does not change its speech source");
        super::super::attach(&mut s, id, "100\t500\tmanually corrected").unwrap();
        assert!(!work.still_current(&s), "a newer transcript must not be overwritten");
        let newer = SpeechClip::prepare(&s, id).unwrap();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips[0].length -= 480;
        assert!(!newer.still_current(&s), "a newly trimmed clip needs a new request");
    }
}
