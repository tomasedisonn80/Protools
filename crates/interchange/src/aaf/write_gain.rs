//! Normalize static gain operations in the linked AAF emitted by the pinned writer.
//!
//! That writer identifies its gain operation as MonoAudioPan and omits Amplitude's type.
//! Retain its SourceClip references and edit geometry, while writing standard gain definitions
//! for the actual channel width. Incoming AAF parsing remains independent of these repairs.

use super::{
    AMPLITUDE, CLASS_COMPOSITION_MOB, CLASS_CONSTANT_VALUE, CLASS_OPERATION_GROUP, MONO_GAIN, Obj, PID_CONSTANT_VALUE, PID_DEF_NAME, PID_MOB_SLOTS,
    PID_OPERATION, PID_OPERATION_DEFINITIONS, PID_OPERATION_PARAMETERS, PID_PARAMETER_DEFINITION, PID_SEQUENCE_COMPONENTS, PID_SLOT_SEGMENT,
    RATIONAL, Result, SF_DATA, SF_STRONG_SET, SF_WEAK_REF, STEREO_GAIN, Store, fail, read_u32,
};
use craft_aaf::model::{CItem, CKind, Document, Gain};
use std::{
    collections::HashMap,
    io::{Cursor, Write},
};

type Output = Store<Cursor<Vec<u8>>>;
type PropertyValues = HashMap<u16, (u16, Vec<u8>)>;

const PID_HEADER_DICTIONARY: u16 = 0x3b04;
const PID_PARAMETER_DEFINITIONS: u16 = 0x2604;
const PID_IDENTIFICATION: u16 = 0x1b01;
const PID_PARAMETER_TYPE: u16 = 0x1f01;
const PID_OPDEF_PARAMETERS: u16 = 0x1e09;
const SF_WEAK_SET: u16 = 0x1a;
const RATIONAL_TYPES: [u16; 2] = [0x0001, 0x0004];
const PID_METATYPE_ID: u16 = 0x0005;
const LEGACY_GAIN_ID: [u8; 16] = [0x93, 0xa8, 0x2e, 0x9d, 0x68, 0x09, 0xd3, 0x11, 0x8a, 0x38, 0, 0x50, 0x04, 0x0e, 0xf7, 0xd2];

#[derive(Copy, Clone, PartialEq, Eq)]
enum Width {
    Mono,
    Stereo,
}

impl Width {
    fn auid(self) -> [u8; 16] {
        match self {
            Self::Mono => MONO_GAIN,
            Self::Stereo => STEREO_GAIN,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Mono => "Mono Audio Gain",
            Self::Stereo => "Stereo Audio Gain",
        }
    }
}

pub(super) fn has_gain(document: &Document) -> bool {
    document
        .compositions
        .iter()
        .flat_map(|composition| &composition.tracks)
        .flat_map(|track| &track.items)
        .any(|item| matches!(item, CItem::Clip(clip) if matches!(clip.gain, Some(Gain::Constant(_)))))
}

pub(super) fn repair(store: &mut Output, document: &Document, header: &Obj, mobs: &[Obj]) -> Result<()> {
    let [composition] = document.compositions.as_slice() else { return Err(fail("Linked AAF gain repair requires one composition")) };
    let mut output = mobs.iter().filter(|mob| mob.is(CLASS_COMPOSITION_MOB));
    let mob = output.next().ok_or_else(|| fail("Exported gain has no composition"))?;
    let slots = store.vector(mob, PID_MOB_SLOTS, "exported composition slots", true)?;
    let audio_slots = slots.get(1..).ok_or_else(|| fail("Exported AAF has no timecode slot"))?;
    if audio_slots.len() != composition.tracks.len() {
        return Err(fail("Exported AAF gain track count differs from the linked edit"));
    }
    let mut widths = Vec::new();
    for (track, slot) in composition.tracks.iter().zip(audio_slots) {
        let width = match (track.kind, track.channels) {
            (CKind::Sound, 1) => Width::Mono,
            (CKind::Sound, 2) => Width::Stereo,
            _ => return Err(fail("Static linked gain requires mono or stereo audio")),
        };
        let seq = store.strong(slot, PID_SLOT_SEGMENT, "exported track sequence")?;
        let segments = store.vector(&seq, PID_SEQUENCE_COMPONENTS, "exported edit components", true)?;
        if segments.len() != track.items.len() {
            return Err(fail("Exported AAF gain clip count differs from the linked edit"));
        }
        for (item, output) in track.items.iter().zip(segments) {
            let CItem::Clip(clip) = item else { continue };
            let Some(gain) = &clip.gain else { continue };
            let Gain::Constant(gain) = gain else { return Err(fail("Linked AAF export only supports static clip gain")) };
            repair_group(store, &output, width, *gain)?;
            if !widths.contains(&width) {
                widths.push(width);
            }
        }
    }
    let dict = store.strong(header, PID_HEADER_DICTIONARY, "exported Dictionary")?;
    repair_definitions(store, &dict, &widths)?;
    repair_amplitude_type(store, &dict)
}

fn repair_group(store: &mut Output, group: &Obj, width: Width, amplitude: f64) -> Result<()> {
    let (form, original) = group.props.get(&PID_OPERATION).ok_or_else(|| fail("Missing exported gain operation reference"))?;
    let (prefix, id) = original.split_at_checked(5).ok_or_else(|| fail("Truncated exported gain operation reference"))?;
    if !group.is(CLASS_OPERATION_GROUP) || *form != SF_WEAK_REF || id != LEGACY_GAIN_ID {
        return Err(fail("Unexpected exported clip gain operation"));
    }
    let reference = [prefix, width.auid().as_slice()].concat();
    let parameters = store.vector(group, PID_OPERATION_PARAMETERS, "exported gain parameters", true)?;
    let [parameter] = parameters.as_slice() else { return Err(fail("Exported clip gain requires one parameter")) };
    if !parameter.is(CLASS_CONSTANT_VALUE) || parameter.data(PID_PARAMETER_DEFINITION) != Some(AMPLITUDE.as_slice()) {
        return Err(fail("Exported clip gain requires constant Amplitude"));
    }
    let mut value = vec![0x4c];
    value.extend_from_slice(&RATIONAL);
    value.extend_from_slice(&gain_rational(amplitude)?);
    update_properties(store, parameter, [(PID_CONSTANT_VALUE, SF_DATA, value)])?;
    update_properties(store, group, [(PID_OPERATION, SF_WEAK_REF, reference)])
}

fn gain_rational(amplitude: f64) -> Result<[u8; 8]> {
    let least = 10_f64.powf(-144.0 / 20.0);
    let greatest = 10_f64.powf(36.0 / 20.0);
    if !amplitude.is_finite() || amplitude < least || amplitude > greatest {
        return Err(fail("Static linked clip gain must be between -144 and +36 dB"));
    }
    // Round the denominator to keep quiet clips precise even when the numerator is small.
    // Stay inside the reader's accepted range when rounding either endpoint.
    let limit = f64::from(i32::MAX);
    let numerator = (amplitude.min(1.0) * limit).floor();
    let denominator = (numerator / amplitude).round().clamp((numerator / greatest).ceil(), (numerator / least).floor().min(limit));
    let mut value = [0; 8];
    value[..4].copy_from_slice(&(numerator as i32).to_le_bytes());
    value[4..].copy_from_slice(&(denominator as i32).to_le_bytes());
    Ok(value)
}

fn repair_definitions(store: &mut Output, dict: &Obj, widths: &[Width]) -> Result<()> {
    let [first, tail @ ..] = widths else { return Err(fail("Exported AAF has no static gain operations")) };
    let set_name = Output::reference(dict, PID_OPERATION_DEFINITIONS, SF_STRONG_SET).ok_or_else(|| fail("Missing exported operation set"))?;
    let set_path = Output::child_path(dict, &format!("{set_name} index"));
    let mut index = store.stream(&set_path)?.ok_or_else(|| fail("Missing exported operation index"))?;
    let entries = store.set_entries(dict, PID_OPERATION_DEFINITIONS, "exported operations")?;
    let (legacy_index, (_, path)) =
        entries.iter().enumerate().find(|(_, (key, _))| key.as_slice() == LEGACY_GAIN_ID).ok_or_else(|| fail("Missing exported gain definition"))?;
    let def = store.object(path)?;
    let (params_form, params_name) = def.props.get(&PID_OPDEF_PARAMETERS).ok_or_else(|| fail("Missing exported gain parameter references"))?;
    let param_index = format!("{} index", super::utf16(params_name));
    let params = store.stream(&Output::child_path(&def, &param_index))?.ok_or_else(|| fail("Missing exported gain parameter index"))?;
    if *params_form != 0x12 || index.get(14) != Some(&16) {
        return Err(fail("Unexpected generated AAF gain dictionary format"));
    }
    let key_start = 15 + legacy_index * 24 + 8;
    index.get_mut(key_start..key_start + 16).ok_or_else(|| fail("Truncated AAF operation index"))?.copy_from_slice(&first.auid());
    write_definition(store, &def, &def.path, *first, params_name)?;
    if let [second] = tail {
        let count = read_u32(&index, 0)?;
        let local = read_u32(&index, 4)?;
        index[..4].copy_from_slice(&(count + 1).to_le_bytes());
        index[4..8].copy_from_slice(&(local + 1).to_le_bytes());
        index.extend_from_slice(&local.to_le_bytes());
        index.extend_from_slice(&1_u32.to_le_bytes());
        index.extend_from_slice(&second.auid());
        let path = Output::child_path(dict, &format!("{set_name}{{{local:x}}}"));
        let clsid = *store.cfb.entry(&def.path).map_err(|error| fail(error.to_string()))?.clsid();
        store.cfb.create_storage(&path).and_then(|()| store.cfb.set_storage_clsid(&path, clsid)).map_err(|error| fail(error.to_string()))?;
        write_definition(store, &def, &path, *second, params_name)?;
        write_stream(store, &format!("{path}/{param_index}"), &params)?;
    }
    write_stream(store, &set_path, &index)
}

fn write_definition(store: &mut Output, original: &Obj, path: &str, width: Width, params_name: &[u8]) -> Result<()> {
    let mut props = original.props.as_ref().clone();
    let name: Vec<u8> = width.name().encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    props.insert(PID_IDENTIFICATION, (SF_DATA, width.auid().to_vec()));
    props.insert(PID_DEF_NAME, (SF_DATA, name));
    props.insert(PID_OPDEF_PARAMETERS, (SF_WEAK_SET, params_name.to_vec()));
    write_properties(store, path, props)
}

fn repair_amplitude_type(store: &mut Output, dict: &Obj) -> Result<()> {
    let entries = store.set_entries(dict, PID_PARAMETER_DEFINITIONS, "exported parameters")?;
    let (_, path) = entries.iter().find(|(key, _)| key.as_slice() == AMPLITUDE).ok_or_else(|| fail("Missing exported Amplitude definition"))?;
    let parameter = store.object(path)?;
    let index = type_reference_index(store)?;
    let mut reference = index.to_le_bytes().to_vec();
    reference.extend_from_slice(&PID_METATYPE_ID.to_le_bytes());
    reference.push(16);
    reference.extend_from_slice(&RATIONAL);
    update_properties(store, &parameter, [(PID_PARAMETER_TYPE, SF_WEAK_REF, reference)])
}

fn type_reference_index(store: &mut Output) -> Result<u16> {
    if let Some(index) = store.weakrefs.iter().position(|path| path.as_slice() == RATIONAL_TYPES) {
        return u16::try_from(index).map_err(|_| fail("Too many AAF weak reference paths"));
    }
    let path = "/referenced properties";
    let mut bytes = store.stream(path)?.ok_or_else(|| fail("Missing AAF weak reference table"))?;
    let count = u16::try_from(store.weakrefs.len()).map_err(|_| fail("Too many AAF weak reference paths"))?;
    let next = count.checked_add(1).ok_or_else(|| fail("Too many AAF weak reference paths"))?;
    let pids = read_u32(&bytes, 3)?;
    bytes[1..3].copy_from_slice(&next.to_le_bytes());
    bytes[3..7].copy_from_slice(&(pids + 3).to_le_bytes());
    bytes.extend(RATIONAL_TYPES.into_iter().chain([0]).flat_map(u16::to_le_bytes));
    write_stream(store, path, &bytes)?;
    store.weakrefs.push(RATIONAL_TYPES.to_vec());
    Ok(count)
}

fn update_properties(store: &mut Output, object: &Obj, changes: impl IntoIterator<Item = (u16, u16, Vec<u8>)>) -> Result<()> {
    let mut properties = object.props.as_ref().clone();
    properties.extend(changes.into_iter().map(|(id, form, value)| (id, (form, value))));
    write_properties(store, &object.path, properties)
}

fn write_properties(store: &mut Output, path: &str, properties: PropertyValues) -> Result<()> {
    let mut properties: Vec<_> = properties.into_iter().collect();
    properties.sort_by_key(|(id, _)| *id);
    let count = u16::try_from(properties.len()).map_err(|_| fail("Too many exported AAF properties"))?;
    let mut bytes = vec![0x4c, 0x20];
    bytes.extend_from_slice(&count.to_le_bytes());
    for (id, (form, payload)) in &properties {
        let length = u16::try_from(payload.len()).map_err(|_| fail("Exported AAF property value is too long"))?;
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(&form.to_le_bytes());
        bytes.extend_from_slice(&length.to_le_bytes());
    }
    for (_, (_, payload)) in properties {
        bytes.extend(payload);
    }
    write_stream(store, &format!("{path}/properties"), &bytes)
}

fn write_stream(store: &mut Output, path: &str, bytes: &[u8]) -> Result<()> {
    store.cfb.create_stream(path).and_then(|mut stream| stream.write_all(bytes)).map_err(|error| fail(format!("{path}: {error}")))
}
