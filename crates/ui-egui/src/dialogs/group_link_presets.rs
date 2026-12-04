use crate::{SoundApp, localization::text};
use serde_json::{Value, json};
use soundcraft_model::{
    CORE_MIX_GROUP_ATTRIBUTES, INSERT_PARAM_GROUP_ATTRIBUTES, INSERT_SLOTS, MAX_NAME_CHARS, MIX_GROUP_PAN_ATTRIBUTE, SEND_LEVEL_GROUP_ATTRIBUTES,
    SEND_SLOTS,
};

/// Mix link settings that can be recalled independently of a group's name and membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupLinkPreset {
    #[serde(default = "default_core_links")]
    pub mix_controls: [bool; CORE_MIX_GROUP_ATTRIBUTES.len()],
    #[serde(default)]
    pub pan: bool,
    pub send_levels: [bool; SEND_SLOTS],
    pub insert_params: [bool; INSERT_SLOTS],
}

const fn default_core_links() -> [bool; CORE_MIX_GROUP_ATTRIBUTES.len()] {
    [true; CORE_MIX_GROUP_ATTRIBUTES.len()]
}

impl Default for GroupLinkPreset {
    fn default() -> Self {
        Self { mix_controls: default_core_links(), pan: false, send_levels: [false; SEND_SLOTS], insert_params: [false; INSERT_SLOTS] }
    }
}

impl GroupLinkPreset {
    pub(super) fn from_attributes(attributes: &[String]) -> Self {
        let linked = |name| attributes.iter().any(|attribute| attribute == name);
        Self {
            mix_controls: CORE_MIX_GROUP_ATTRIBUTES.map(linked),
            pan: linked(MIX_GROUP_PAN_ATTRIBUTE),
            send_levels: SEND_LEVEL_GROUP_ATTRIBUTES.map(linked),
            insert_params: INSERT_PARAM_GROUP_ATTRIBUTES.map(linked),
        }
    }

    fn enabled_mix_controls(self) -> impl Iterator<Item = &'static str> {
        CORE_MIX_GROUP_ATTRIBUTES
            .into_iter()
            .zip(self.mix_controls)
            .filter_map(|(attribute, on)| on.then_some(attribute))
            .chain(self.pan.then_some(MIX_GROUP_PAN_ATTRIBUTE))
    }

    pub(super) fn command_params(self) -> Value {
        let controls: Vec<_> = self.enabled_mix_controls().collect();
        let levels: Vec<_> = self.send_levels.into_iter().enumerate().filter_map(|(slot, on)| on.then_some(slot)).collect();
        let inserts: Vec<_> = self.insert_params.into_iter().enumerate().filter_map(|(slot, on)| on.then_some(slot)).collect();
        json!({"mix_controls": controls, "send_levels": levels, "insert_params": inserts})
    }
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, name: &mut String, links: &mut GroupLinkPreset) -> bool {
    let focused = preset_controls(app, ui, name, links);
    show_links(ui, links);
    focused
}

pub(super) fn show_links(ui: &mut egui::Ui, links: &mut GroupLinkPreset) {
    ui.label(text("Link mix controls"));
    ui.horizontal_wrapped(|ui| {
        for (label, on) in ["Volume", "Mute", "Solo", "Record Enable"].into_iter().zip(&mut links.mix_controls) {
            crate::widgets::checkbox(ui, on, text(label));
        }
        crate::widgets::checkbox(ui, &mut links.pan, text("Pan"));
    });
    ui.label(text("Link send levels"));
    ui.horizontal_wrapped(|ui| {
        for (slot, on) in links.send_levels.iter_mut().enumerate() {
            crate::widgets::checkbox(ui, on, crate::localized_format!("Send {} level", char::from(b'A' + slot as u8)));
        }
    });
    ui.collapsing(text("Link insert controls"), |ui| {
        ui.horizontal_wrapped(|ui| {
            for (slot, on) in links.insert_params.iter_mut().enumerate() {
                crate::widgets::checkbox(ui, on, crate::localized_format!("Insert {} parameters", char::from(b'A' + slot as u8)));
            }
        });
    });
}

fn preset_controls(app: &mut SoundApp, ui: &mut egui::Ui, name: &mut String, links: &mut GroupLinkPreset) -> bool {
    let presets = &mut app.ui.group_link_presets;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!presets.is_empty(), |ui| {
            ui.menu_button(text("Recall Link Preset"), |ui| {
                for (preset_name, preset) in presets.iter() {
                    if ui.button(preset_name).clicked() {
                        *links = *preset;
                        name.clone_from(preset_name);
                        ui.close();
                    }
                }
            });
        });
        let field = ui.add(egui::TextEdit::singleline(name).hint_text(text("Link Preset Name")).desired_width(140.0).char_limit(MAX_NAME_CHARS));
        let focused = field.has_focus() || field.lost_focus();
        crate::widgets::named_text_field(field, text("Link Preset Name"));
        let name = name.trim();
        let valid = !name.is_empty() && !name.chars().any(char::is_control);
        let action = if presets.contains_key(name) { "Update Link Preset" } else { "Save Link Preset" };
        if ui.add_enabled(valid, egui::Button::new(text(action))).clicked() {
            presets.insert(name.to_owned(), *links);
            app.recent_changed = true;
        }
        focused
    })
    .inner
}
