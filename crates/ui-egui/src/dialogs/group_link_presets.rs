use crate::{SoundApp, localization::text};
use soundcraft_model::{INSERT_SLOTS, MAX_NAME_CHARS, SEND_SLOTS};

/// Mix link settings that can be recalled independently of a group's name and membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupLinkPreset {
    pub send_levels: [bool; SEND_SLOTS],
    pub insert_params: [bool; INSERT_SLOTS],
}

pub(super) fn show(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    name: &mut String,
    send_levels: &mut [bool; SEND_SLOTS],
    insert_params: &mut [bool; INSERT_SLOTS],
) -> bool {
    let presets = &mut app.ui.group_link_presets;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!presets.is_empty(), |ui| {
            ui.menu_button(text("Recall Link Preset"), |ui| {
                for (preset_name, preset) in presets.iter() {
                    if ui.button(preset_name).clicked() {
                        *send_levels = preset.send_levels;
                        *insert_params = preset.insert_params;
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
            presets.insert(name.to_owned(), GroupLinkPreset { send_levels: *send_levels, insert_params: *insert_params });
            app.recent_changed = true;
        }
        focused
    })
    .inner
}
