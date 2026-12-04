use crate::{Session, SourceAudio, Strip, midi::PoolSample};
use soundcraft_dsp::PadSample;
use soundcraft_model::{Insert, SourceId, drum_samples::drum_samples};
use std::sync::Arc;

pub(crate) type LoadedPad = (u8, SourceId, Option<Arc<SourceAudio>>);

/// Configure only changed pads. Unchanged one-shots keep ringing through graph updates.
pub(crate) fn sync(strip: &mut Strip, insert: Option<&Insert>, session: &Session) {
    let Some(instrument) = &mut strip.instrument else { return };
    let mut keep = [false; 128];
    for (note, id) in insert.into_iter().flat_map(drum_samples) {
        let audio = session.pool.get(id);
        keep[usize::from(note)] = true;
        let entry = strip.drum_samples.iter_mut().find(|(pad, _, _)| *pad == note);
        if entry.as_ref().is_some_and(|(_, last, current)| {
            *last == id
                && match (current.as_ref(), audio) {
                    (Some(before), Some(after)) => Arc::ptr_eq(before, after),
                    (None, None) => true,
                    _ => false,
                }
        }) {
            continue;
        }
        let sample = audio.map_or(PadSample::Missing, |audio| PadSample::Audio(Arc::new(PoolSample(Arc::clone(audio)))));
        instrument.plugin.set_pad_sample(note, sample);
        let loaded = (note, id, audio.cloned());
        if let Some(entry) = entry {
            *entry = loaded;
        } else {
            strip.drum_samples.push(loaded);
        }
    }
    strip.drum_samples.retain(|(note, _, _)| {
        let keep = keep[usize::from(*note)];
        if !keep {
            instrument.plugin.set_pad_sample(*note, PadSample::Unassigned);
        }
        keep
    });
}
