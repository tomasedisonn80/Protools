//! Map the supported MIDINameDocument patch attributes to a session's device definitions.
use super::{Definition, NamedBank, NamedPatch};
use craft_xml::{Doctype, El, Limits, Options};
use std::collections::BTreeMap;

pub(super) const MAX_BYTES: usize = 512 * 1024;

pub(super) fn read(bytes: &[u8]) -> Result<Definition, String> {
    let options = Options {
        limits: Limits { max_input: MAX_BYTES, max_depth: 24, max_nodes: 16_000, max_attrs: 16, ..Limits::DEFAULT },
        strict: true,
        doctype: Doctype::RejectInternalSubset,
        ..Options::default()
    };
    let root = options.parse(bytes).map_err(|error| error.to_string())?;
    if root.name != "MIDINameDocument" {
        return Err("expected a MIDINameDocument".into());
    }
    let device = root.child("MasterDeviceNames").ok_or("a MIDI name document needs a device")?;
    if root.children("MasterDeviceNames").count() != 1 || device.children("Model").count() != 1 {
        return Err("import one MIDI device model at a time".into());
    }
    let manufacturer = child_name(device, "Manufacturer")?;
    let model = child_name(device, "Model")?;
    let banks = banks(device)?;
    Ok(Definition { id: serde_json::json!([manufacturer, model]).to_string(), manufacturer, model, banks })
}

fn child_name(element: &El, tag: &str) -> Result<String, String> {
    element.child_text(tag).and_then(|text| name(&text)).ok_or_else(|| format!("missing or invalid {tag}"))
}

fn name(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= 256 && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

fn named(element: &El) -> Result<String, String> {
    element.attr("Name").and_then(name).ok_or_else(|| format!("{} needs a name", element.name))
}

fn banks(device: &El) -> Result<Vec<NamedBank>, String> {
    let mut lists = BTreeMap::new();
    for list in device.children("PatchNameList") {
        if lists.insert(named(list)?, list).is_some() {
            return Err("duplicate patch list name".into());
        }
    }
    let mut banks = Vec::<NamedBank>::new();
    for bank in device.children("ChannelNameSet").flat_map(|set| set.children("PatchBank")) {
        let list = patch_list(bank, &lists)?;
        let new = NamedBank { name: named(bank)?, address: bank_address(bank)?, patches: patches(list)? };
        if let Some(old) = banks.iter().find(|old| old.address == new.address) {
            if *old != new {
                return Err("two different banks use the same MIDI bank address".into());
            }
        } else {
            banks.push(new);
        }
    }
    if banks.is_empty() {
        return Err("the device does not contain any named patch banks".into());
    }
    Ok(banks)
}

fn patch_list<'a>(bank: &'a El, lists: &BTreeMap<String, &'a El>) -> Result<&'a El, String> {
    if let Some(list) = bank.child("PatchNameList") {
        return Ok(list);
    }
    let list = bank.child_attr("UsePatchNameList", "Name").ok_or("a patch bank needs a patch list")?;
    lists.get(list).copied().ok_or_else(|| format!("unknown patch list {list}"))
}

fn bank_address(bank: &El) -> Result<[u8; 2], String> {
    let changes = bank.child("MIDICommands").ok_or("a patch bank needs MIDI Bank Select commands")?;
    let mut select = [None, None];
    for change in changes.children("ControlChange") {
        let index = match change.attr("Control") {
            Some("0") => 0,
            Some("32") => 1,
            _ => continue,
        };
        let value = data_byte(change.attr("Value")).ok_or("a bank value must be from 0 to 127")?;
        if select[index].replace(value).is_some() {
            return Err("duplicate Bank Select command".into());
        }
    }
    if select == [None, None] {
        return Err("a patch bank needs MIDI Bank Select commands".into());
    }
    Ok(select.map(Option::unwrap_or_default))
}

fn patches(list: &El) -> Result<Vec<NamedPatch>, String> {
    let mut programs = [false; 128];
    let mut patches = Vec::new();
    for patch in list.children("Patch") {
        let message = patch.child("PatchMIDICommands").and_then(|commands| commands.child("ProgramChange"));
        let program = data_byte(patch.attr("ProgramChange").or_else(|| message.and_then(|element| element.attr("Number"))))
            .ok_or("a patch needs a MIDI program from 0 to 127")?;
        if std::mem::replace(&mut programs[usize::from(program)], true) {
            return Err("a bank cannot contain two names for the same program".into());
        }
        patches.push(NamedPatch { name: named(patch)?, program });
    }
    if patches.is_empty() {
        return Err("a patch bank must contain at least one named patch".into());
    }
    Ok(patches)
}

fn data_byte(value: Option<&str>) -> Option<u8> {
    value?.parse().ok().filter(|value| *value < 128)
}
