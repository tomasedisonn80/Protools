//! Assemble ordered mono legs from an explicitly declared Audio Channel Combiner.

use super::{
    Builder, CLASS_OPERATION_GROUP, CLASS_SOURCE_CLIP, MONO_GAIN, Obj, PID_DEF_NAME, PID_OPERATION, PID_OPERATION_DEFINITIONS, PID_OPERATION_INPUTS,
    PID_OPERATION_PARAMETERS, Q, Result, SF_STRONG_SET, SF_WEAK_REF, STEREO_GAIN, Store, embedded_key, fail, read_u16,
};
use crate::{LinkedChannel, Media};
use std::io::{Read, Seek};

const CLASS_OPERATION_DEFINITION: &str = "0d010101-0101-1c00-060e-2b3402060101";
const PID_OPERATION_TIME_WARP: u16 = 0x1E02;
const PID_OPERATION_NUMBER_INPUTS: u16 = 0x1E07;

impl<F: Read + Seek> Builder<'_, F> {
    pub(super) fn is_channel_combiner(&mut self, group: &Obj) -> Result<bool> {
        if !group.is(CLASS_OPERATION_GROUP) {
            return Ok(false);
        }
        let Some((SF_WEAK_REF, reference)) = group.props.get(&PID_OPERATION) else { return Ok(false) };
        let [_, _, 0x01, 0x1b, 16, key @ ..] = reference.as_slice() else { return Ok(false) };
        if key.len() != 16 {
            return Err(fail("Invalid AAF operation definition ID"));
        }
        if key == MONO_GAIN || key == STEREO_GAIN {
            return Ok(false);
        }
        if let Some(cached) = self.channel_combiners.get(key) {
            return Ok(*cached);
        }
        let index = usize::from(read_u16(reference, 0)?);
        let (last, walk) =
            self.store.weakrefs.get(index).and_then(|path| path.split_last()).ok_or_else(|| fail("Invalid AAF operation reference"))?;
        if *last != PID_OPERATION_DEFINITIONS {
            return Err(fail("Invalid AAF operation dictionary reference"));
        }
        let last = *last;
        let walk = walk.to_vec();
        let mut owner = self.root.clone();
        for pid in walk {
            owner = self.store.strong(&owner, pid, "operation dictionary owner")?;
        }
        let Some((_, path)) = self.store.set_entries(&owner, last, "operation definitions")?.into_iter().find(|(id, _)| id == key) else {
            return Err(fail("AAF operation definition not found"));
        };
        let def = self.store.object(&path)?;
        let name = def.string(PID_DEF_NAME).unwrap_or_default();
        let name = name.strip_prefix("OperationDef_").unwrap_or(&name);
        let combiner = matches!(name, "AudioChannelCombiner" | "Audio Channel Combiner");
        if combiner {
            if !def.is(CLASS_OPERATION_DEFINITION)
                || !matches!(def.u32(PID_OPERATION_NUMBER_INPUTS, "NumberInputs")? as i32, 2 | -1)
                || def.data(PID_OPERATION_TIME_WARP).is_some_and(|value| value != [0])
            {
                return Err(fail("Unsupported Audio Channel Combiner definition"));
            }
        }
        self.channel_combiners.insert(key.to_vec(), combiner);
        Ok(combiner)
    }

    pub(super) fn resolve_channel_combiner(&mut self, group: &Obj, rate: Q) -> Result<(String, Q)> {
        let params = if Store::<F>::reference(group, PID_OPERATION_PARAMETERS, SF_STRONG_SET).is_some() {
            self.store.set(group, PID_OPERATION_PARAMETERS, "combiner parameters")?
        } else {
            self.store.vector(group, PID_OPERATION_PARAMETERS, "combiner parameters", false)?
        };
        let len = group.length()?;
        let inputs = self.store.vector(group, PID_OPERATION_INPUTS, "combiner inputs", true)?;
        let [left, right] = inputs.as_slice() else { return Err(fail("Audio Channel Combiner requires two ordered input clips")) };
        if !params.is_empty() || !left.is(CLASS_SOURCE_CLIP) || !right.is(CLASS_SOURCE_CLIP) || left.length()? != len || right.length()? != len {
            return Err(fail("Audio Channel Combiner requires two equal-length source clips without processing"));
        }
        let (left, left_offset) = self.resolve(left, rate.clone(), Q::int(0), &mut Vec::new())?;
        let (right, right_offset) = self.resolve(right, rate.clone(), Q::int(0), &mut Vec::new())?;
        if let Some(missing) = self.missing.iter().find(|source| source.key == left || source.key == right) {
            return Ok((missing.key.clone(), Q::int(0)));
        }
        let left = self.mono_leg(&left)?;
        let right = self.mono_leg(&right)?;
        if left.sample_rate != right.sample_rate {
            return Err(fail("The two linked mono channels must have the same native sample rate"));
        }
        let sample_rate = left.sample_rate;
        let left_frame = whole_samples(left_offset, sample_rate)?;
        let right_frame = whole_samples(right_offset, sample_rate)?;
        let before = left_frame.min(right_frame);
        let starts = [left_frame - before, right_frame - before];
        // Preserve the maximal shared handles. Since both channel timelines advance at the same
        // rate, dropping any unpaired leading samples makes the edit sample-accurate on both sides.
        let frames = left.frames.saturating_sub(starts[0]).min(right.frames.saturating_sub(starts[1]));
        let length = whole_samples(Q::int(len).div(rate)?, sample_rate)?;
        if before.checked_add(length).is_none_or(|end| end > frames) {
            return Err(fail("Split-channel edit exceeds its shared source frames"));
        }

        let key = format!("{}+{}@{}:{}", left.key, right.key, starts[0], starts[1]);
        let before = i64::try_from(before).map_err(|_| fail("Split-channel handle length overflow"))?;
        let offset = Q::int(before).div(Q::int(i64::from(sample_rate)))?;
        if !self.sources.iter().any(|source| source.key == key) {
            let mut name = format!("{} / {}", left.name, right.name);
            soundcraft_model::truncate_chars(&mut name, soundcraft_model::MAX_NAME_CHARS);
            let pair = [(left, starts[0]), (right, starts[1])].map(|(source, start)| LinkedChannel {
                path: source.path.clone(),
                frames: source.frames,
                start,
            });
            self.sources.push(Media {
                path: format!("aaf-split:{key}"),
                key: key.clone(),
                name,
                channels: 2,
                frames,
                sample_rate,
                linked_channels: Some(pair),
            });
        }
        Ok((key, offset))
    }

    fn mono_leg(&self, key: &str) -> Result<&Media> {
        self.sources
            .iter()
            .find(|media| media.key == key && media.channels == 1 && embedded_key(&media.path).is_none())
            .ok_or_else(|| fail("Audio Channel Combiner inputs must be linked mono PCM sources"))
    }
}

fn whole_samples(time: Q, rate: u32) -> Result<u64> {
    let samples = time.n.checked_mul(i128::from(rate)).ok_or_else(|| fail("Split-channel sample offset overflow"))?;
    if samples % time.d != 0 {
        return Err(fail("Split-channel edit does not align to native PCM samples"));
    }
    u64::try_from(samples / time.d).map_err(|_| fail("Invalid split-channel sample offset"))
}
