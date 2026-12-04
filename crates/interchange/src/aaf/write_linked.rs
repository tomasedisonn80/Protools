//! Emit whole-file interleaved stereo references in SoundCraft's AAF export.

use super::embedded::{PID_ESSENCE_STREAM, SF_DATA_STREAM};
use super::{
    CLASS_SOURCE_MOB, Obj, PID_CONTENT_ESSENCE, PID_CONTENT_MOBS, PID_HEADER, PID_HEADER_CONTENT, PID_MOB_SLOTS, PID_SLOT_PHYSICAL,
    PID_SOURCE_MOB_DESCRIPTOR, Result, SF_DATA, Store, descriptor_error, fail, property_error,
};
use craft_aaf::aaf::properties::Properties;
use craft_aaf::{Report, aaf::WriteOptions, model::Document};
use std::io::{Cursor, Write};

pub fn write_audio_aaf(document: &Document, options: &WriteOptions<'_>, report: &mut Report) -> Result<Vec<u8>> {
    let bytes = craft_aaf::aaf::write(document, options, report).map_err(|error| fail(error.to_string()))?;
    let stereo = document.sources.iter().filter(|source| source.channel.is_none() && source.file_channels == 2 && source.channels == 2).count();
    let repair_gain = super::write_gain::has_gain(document);
    let embedded = document.sources.iter().filter(|source| source.embedded.is_some()).count();
    if stereo == 0 && !repair_gain && embedded == 0 {
        return Ok(bytes);
    }
    let mut store = Store::open(Cursor::new(bytes))?;
    let root = store.object("/")?;
    let header = store.strong(&root, PID_HEADER, "Header")?;
    let content = store.strong(&header, PID_HEADER_CONTENT, "ContentStorage")?;
    let mobs = store.set(&content, PID_CONTENT_MOBS, "mobs")?;
    if embedded != 0 {
        let streams = store.set(&content, PID_CONTENT_ESSENCE, "essence data")?;
        if streams.len() != embedded {
            return Err(fail("Embedded AAF stream count differs from the selected sources"));
        }
        for stream in streams {
            mark_opaque_stream(&mut store, &stream)?;
        }
    }
    if repair_gain {
        super::write_gain::repair(&mut store, document, &header, &mobs)?;
    }
    let mut marked = 0;
    for mob in mobs {
        if !mob.is(CLASS_SOURCE_MOB) {
            continue;
        }
        let Some(desc) = store.opt_strong(&mob, PID_SOURCE_MOB_DESCRIPTOR, "EssenceDescription")? else { continue };
        let Some(fields) = desc.audio_descriptor() else { continue };
        if fields.pcm_channels().map_err(|error| descriptor_error("Channels", error))? != Some(2) {
            continue;
        }
        let slots = store.vector(&mob, PID_MOB_SLOTS, "mob slots", true)?;
        let [slot] = slots.as_slice() else { return Err(fail("Expected one file slot for interleaved stereo AAF export")) };
        mark_whole_file(&mut store, slot)?;
        marked += 1;
    }
    if marked != stereo {
        return Err(fail("Exported stereo AAF file slot count differs from the selected sources"));
    }
    store.cfb.flush().map_err(|error| fail(error.to_string()))?;
    Ok(store.cfb.into_inner().into_inner())
}

fn mark_whole_file(store: &mut Store<Cursor<Vec<u8>>>, slot: &Obj) -> Result<()> {
    let path = Store::<Cursor<Vec<u8>>>::child_path(slot, "properties");
    let mut bytes = store.stream(&path)?.ok_or_else(|| fail("Exported AAF file slot properties are missing"))?;
    let properties = Properties::new(&bytes).map_err(|error| property_error(&path, error))?;
    for property in properties {
        let property = property.map_err(|error| property_error(&path, error))?;
        if property.id == PID_SLOT_PHYSICAL && property.form == SF_DATA && property.payload.len() == 4 {
            // PhysicalTrackNumber is distinct from the SlotID that the MasterMob references.
            // Zero denotes the whole interleaved file, while one names its first physical channel.
            let start = property.payload.as_ptr().addr() - bytes.as_ptr().addr();
            bytes[start..start + 4].copy_from_slice(&0u32.to_le_bytes());
            return store.cfb.open_stream(&path).and_then(|mut stream| stream.write_all(&bytes)).map_err(|error| fail(error.to_string()));
        }
    }
    Err(fail("Exported AAF file slot is missing its physical track number"))
}

/// The stream reference uses unspecified byte order for opaque PCM essence. This does not
/// change the PCM samples or the UTF-16LE stream name in the AAF compound file.
fn mark_opaque_stream(store: &mut Store<Cursor<Vec<u8>>>, essence: &Obj) -> Result<()> {
    let path = Store::<Cursor<Vec<u8>>>::child_path(essence, "properties");
    let mut bytes = store.stream(&path)?.ok_or_else(|| fail("Exported AAF essence properties are missing"))?;
    let properties = Properties::new(&bytes).map_err(|error| property_error(&path, error))?;
    for property in properties {
        let property = property.map_err(|error| property_error(&path, error))?;
        if property.id == PID_ESSENCE_STREAM && property.form == SF_DATA_STREAM && matches!(property.payload.first(), Some(0x4c | 0x55)) {
            let start = property.payload.as_ptr().addr() - bytes.as_ptr().addr();
            bytes[start] = 0x55;
            return store.cfb.open_stream(&path).and_then(|mut stream| stream.write_all(&bytes)).map_err(|error| fail(error.to_string()));
        }
    }
    Err(fail("Exported AAF essence is missing its stream reference"))
}
