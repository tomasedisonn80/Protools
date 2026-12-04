use crate::{Session, SourceAudio, Strip, midi::PoolSample};
use soundcraft_dsp::PadSample;
use soundcraft_model::{
    Insert, SourceId,
    drum_samples::{DrumLayer, drum_samples},
};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) type LoadedPads = BTreeMap<DrumLayer, (SourceId, Option<Arc<SourceAudio>>)>;

/// Configure only changed pads. Unchanged one-shots keep ringing through graph updates.
pub(crate) fn sync(strip: &mut Strip, insert: Option<&Insert>, session: &Session) {
    let Some(instrument) = &mut strip.instrument else { return };
    let mut keep = [0u128; 128];
    for (layer, id) in insert.into_iter().flat_map(drum_samples) {
        let audio = session.pool.get(id);
        keep[usize::from(layer.note)] |= 1 << layer.minimum_velocity;
        if strip.drum_samples.get(&layer).is_some_and(|(last, current)| {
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
        instrument.plugin.set_pad_sample(layer.note, layer.minimum_velocity, sample);
        strip.drum_samples.insert(layer, (id, audio.cloned()));
    }
    strip.drum_samples.retain(|layer, _| {
        let keep = keep[usize::from(layer.note)] & (1 << layer.minimum_velocity) != 0;
        if !keep {
            instrument.plugin.set_pad_sample(layer.note, layer.minimum_velocity, PadSample::Unassigned);
        }
        keep
    });
}
