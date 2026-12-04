use crate::{Session, SourceAudio, Strip, midi::PoolSample};
use soundcraft_dsp::PadSample;
use soundcraft_model::{
    Insert,
    drum_samples::{DrumLayer, DrumSample, drum_samples},
};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) struct LoadedPad {
    entry: DrumSample,
    audio: Option<Arc<SourceAudio>>,
    retained: bool,
}

pub(crate) type LoadedPads = BTreeMap<DrumLayer, LoadedPad>;

/// Configure only changed pads. Unchanged one-shots keep ringing through graph updates.
pub(crate) fn sync(strip: &mut Strip, insert: Option<&Insert>, session: &Session) {
    let Some(instrument) = &mut strip.instrument else { return };
    for pad in strip.drum_samples.values_mut() {
        pad.retained = false;
    }
    for (layer, entry) in insert.into_iter().flat_map(drum_samples) {
        let audio = session.pool.get(entry.source);
        if let Some(previous) = strip.drum_samples.get_mut(&layer)
            && previous.entry == entry
            && match (previous.audio.as_ref(), audio) {
                (Some(before), Some(after)) => Arc::ptr_eq(before, after),
                (None, None) => true,
                _ => false,
            }
        {
            previous.retained = true;
            continue;
        }
        let sample = audio.map_or(PadSample::Missing, |audio| PadSample::Audio { source: Arc::new(PoolSample(Arc::clone(audio))), gain: entry.gain });
        instrument.plugin.set_pad_sample(layer.note, layer.minimum_velocity, layer.slot, sample);
        strip.drum_samples.insert(layer, LoadedPad { entry, audio: audio.cloned(), retained: true });
    }
    strip.drum_samples.retain(|layer, pad| {
        if !pad.retained {
            instrument.plugin.set_pad_sample(layer.note, layer.minimum_velocity, layer.slot, PadSample::Unassigned);
        }
        pad.retained
    });
}
