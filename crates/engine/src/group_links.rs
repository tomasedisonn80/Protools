//! Session-wide link settings chosen by individual mix groups.

use soundcraft_model::{
    CORE_MIX_GROUP_ATTRIBUTES, EditState, Group, INSERT_PARAM_GROUP_ATTRIBUTES, MIX_GROUP_PAN_ATTRIBUTE, SEND_LEVEL_GROUP_ATTRIBUTES,
};

const FOLLOWS_SHARED: &str = "soundcraft.group.shared";
const SHARED_PREFIX: &str = "soundcraft.group.shared:";

pub fn follows_shared(group: &Group) -> bool {
    group.attributes.iter().any(|name| name == FOLLOWS_SHARED)
}

pub(crate) fn set_follows_shared(group: &mut Group, follows: bool) {
    if follows == follows_shared(group) {
        return;
    }
    if follows {
        group.attributes.push(FOLLOWS_SHARED.to_owned());
    } else {
        group.attributes.retain(|name| name != FOLLOWS_SHARED);
    }
}

pub(crate) fn mix_linked(edit: &EditState, group: &Group, attribute: &str) -> bool {
    if follows_shared(group) { shared_linked(edit, attribute) } else { group.attributes.iter().any(|name| name == attribute) }
}

pub fn shared_attributes(edit: &EditState) -> Vec<String> {
    CORE_MIX_GROUP_ATTRIBUTES
        .into_iter()
        .chain([MIX_GROUP_PAN_ATTRIBUTE])
        .chain(SEND_LEVEL_GROUP_ATTRIBUTES)
        .chain(INSERT_PARAM_GROUP_ATTRIBUTES)
        .filter(|name| shared_linked(edit, name))
        .map(str::to_owned)
        .collect()
}

fn shared_linked(edit: &EditState, attribute: &str) -> bool {
    edit.values.get(&format!("{SHARED_PREFIX}{attribute}")).map_or(CORE_MIX_GROUP_ATTRIBUTES.contains(&attribute), |value| *value == 1.0)
}

pub(crate) fn set_shared(edit: &mut EditState, controls: &[&str], enabled: &[String]) {
    for &control in controls {
        let active = enabled.iter().any(|name| name == control);
        let key = format!("{SHARED_PREFIX}{control}");
        if active == CORE_MIX_GROUP_ATTRIBUTES.contains(&control) {
            edit.values.remove(&key);
        } else {
            edit.values.insert(key, if active { 1.0 } else { 0.0 });
        }
    }
}
