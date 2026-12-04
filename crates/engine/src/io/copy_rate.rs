//! Move a detached session onto a new sample grid before publishing its portable media.
use super::{AudioBuffer, EngineError, Result, Session, SourceAudio, import_bwf, native_source};
use soundcraft_model::source_timestamp::{set_source_user_timestamp, source_user_timestamp};
use soundcraft_model::{Clip, ClipContent, EditState};
use soundcraft_time::{MAX_POSITION, Range, SampleRate, Samples};
use std::collections::HashMap;
use std::sync::Arc;

const COMMAND: &str = "session.save_copy";

#[derive(Clone, Copy)]
pub(crate) struct CopyRate {
    from: u32,
    to: u32,
}

impl CopyRate {
    pub(super) fn new(from: SampleRate, to: SampleRate) -> Self {
        Self { from: from.hz(), to: to.hz() }
    }

    fn unsigned(self, sample: u64) -> Result<u64> {
        let from = u128::from(self.from);
        let scaled = (u128::from(sample) * u128::from(self.to) + from / 2) / from;
        u64::try_from(scaled).map_err(|_| bad("a source timestamp exceeds the new sample grid"))
    }

    pub(crate) fn at(self, sample: Samples) -> Result<Samples> {
        let scaled = self.unsigned(sample.unsigned_abs())?;
        if scaled > MAX_POSITION as u64 {
            return Err(bad("a sample position exceeds the session limit after conversion"));
        }
        Ok(scaled as Samples * sample.signum())
    }

    pub(crate) fn times(self, range: Range) -> Result<Range> {
        Ok(Range::new(self.at(range.start)?, self.at(range.end)?))
    }

    fn number(self, original: f64) -> f64 {
        original * f64::from(self.to) / f64::from(self.from)
    }

    pub(crate) fn clip(self, clip: &mut Clip) -> Result<()> {
        let start = clip.start;
        let end = clip.end();
        let bounds = self.times(clip.range())?;
        if bounds.is_empty() {
            return Err(bad(format!("the new sample rate cannot represent the length of {}", clip.name)));
        }
        if let ClipContent::Audio { offset, .. } | ClipContent::Video { offset, .. } = &mut clip.content {
            *offset = self.at(*offset)?;
        }
        clip.start = bounds.start;
        clip.length = bounds.len();
        clip.sync_point = self.at(start.saturating_add(clip.sync_point))? - bounds.start;
        clip.fade_in.len = self.at(start.saturating_add(clip.fade_in.len))? - bounds.start;
        clip.fade_out.len = bounds.end - self.at(end.saturating_sub(clip.fade_out.len))?;
        for (frame, _) in &mut clip.gain_env {
            *frame = self.at(start.saturating_add(*frame))? - bounds.start;
        }
        clip.gain_env.dedup_by(|later, earlier| {
            if later.0 == earlier.0 {
                earlier.1 = later.1;
                true
            } else {
                false
            }
        });
        Ok(())
    }
}

pub(super) fn convert(session: &mut Session, rate: SampleRate) -> Result<()> {
    let scale = CopyRate::new(session.sample_rate, rate);
    convert_positions(session, scale)?;
    convert_media(session, scale)?;
    session.sample_rate = rate;
    crate::cmd::clip_warp::live::rebuild_for_rate(session)
}

fn convert_positions(session: &mut Session, scale: CopyRate) -> Result<()> {
    session.timecode_start = scale.at(session.timecode_start)?;
    for (position, _) in &mut session.key_signatures {
        *position = scale.at(*position)?;
    }
    for marker in &mut session.markers {
        let converted = scale.times(Range::new(marker.start, marker.end))?;
        marker.start = converted.start;
        marker.end = converted.end;
    }
    if let Some(tone) = &mut session.room_tone {
        let span = scale.times(Range::new(tone.offset, tone.offset.saturating_add(tone.length)))?;
        if span.is_empty() {
            return Err(bad("the room tone range is shorter than one sample at the new rate"));
        }
        tone.offset = span.start;
        tone.length = span.len();
    }
    for track in &mut session.tracks {
        for clip in track.playlists.iter_mut().flat_map(|playlist| &mut playlist.clips) {
            scale.clip(clip)?;
        }
        for lane in &mut track.automation {
            for point in &mut lane.points {
                point.at = scale.at(point.at)?;
            }
            lane.points.dedup_by(|later, earlier| {
                if later.at == earlier.at {
                    earlier.value = later.value;
                    true
                } else {
                    false
                }
            });
        }
    }
    convert_edit_state(&mut session.edit, scale)?;
    crate::cmd::clip_warp::convert_copy_rate(session, scale)?;
    crate::cmd::convert_loop_copy_rate(session, scale)?;
    crate::captured_clips::convert_copy_rate(session, scale)?;
    crate::clip_group_file::convert_copy_rate(session, scale)?;
    super::range_copy::convert_copy_rate(session, scale)?;
    Ok(())
}

fn convert_edit_state(edit: &mut EditState, scale: CopyRate) -> Result<()> {
    edit.selection = scale.times(edit.selection)?;
    edit.timeline_selection = scale.times(edit.timeline_selection)?;
    edit.playhead = scale.at(edit.playhead)?;
    edit.pre_roll = scale.at(edit.pre_roll)?;
    edit.post_roll = scale.at(edit.post_roll)?;
    edit.zoom.scroll = scale.at(edit.zoom.scroll)?;
    edit.zoom.samples_per_px = scale.number(edit.zoom.samples_per_px);
    for preset in &mut edit.zoom.presets {
        *preset = scale.number(*preset);
    }
    if let Some(zoom) = &mut edit.zoom_toggle {
        zoom.scroll = scale.at(zoom.scroll)?;
        zoom.samples_per_px = scale.number(zoom.samples_per_px);
    }
    for (key, value) in &mut edit.values {
        if matches!(key.as_str(), "transport.dynamic_start" | soundcraft_model::FEET_FRAMES_START | soundcraft_mix::MIDI_GLOBAL_PLAYBACK_OFFSET_KEY)
            || key.starts_with("clip.len0.")
            || key.strip_prefix("elastic.").and_then(|tail| tail.split_once('.')).is_some_and(|(_, field)| matches!(field, "off" | "len"))
        {
            *value = scale.at(soundcraft_time::to_samples(*value))? as f64;
        }
    }
    Ok(())
}

fn convert_media(session: &mut Session, scale: CopyRate) -> Result<()> {
    let mut converted = HashMap::new();
    for index in 0..session.sources.len() {
        let source = &session.sources[index];
        let id = source.id;
        let original = session.pool.get(id).cloned().ok_or_else(|| bad(format!("{}: audio is offline", source.name)))?;
        let key = Arc::as_ptr(&original);
        let audio = match converted.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
            std::collections::hash_map::Entry::Vacant(entry) => Arc::clone(entry.insert(resample(&original.buffer, scale.to, &source.name)?)),
        };
        let user_stamp = source_user_timestamp(session, id).map(|stamp| scale.at(stamp)).transpose()?;
        let has_time_reference = source.time_reference != 0
            || super::field_recorder::field_recorder_metadata(session, id).is_some_and(|metadata| metadata.has_sync_reference);
        let source = &mut session.sources[index];
        source.frames = audio.frames() as u64;
        source.sample_rate = scale.to;
        source.time_reference = scale.unsigned(source.time_reference)?;
        source.unsaved = true;
        if has_time_reference {
            import_bwf::mark(session, id);
        }
        native_source::remove(session, id);
        set_source_user_timestamp(session, id, user_stamp);
        session.pool.insert(id, audio);
    }
    Ok(())
}

fn resample(original: &AudioBuffer, rate: u32, name: &str) -> Result<Arc<SourceAudio>> {
    let audio = super::import::at_rate(original.clone(), rate, super::import::MAX_IMPORT_SAMPLES)
        .map_err(|error| bad(format!("{name}: {}", error.message("converted audio is too large to copy"))))?;
    Ok(Arc::new(SourceAudio::new(audio)))
}

fn bad(message: impl Into<String>) -> EngineError {
    EngineError::BadParams(COMMAND.into(), message.into())
}
