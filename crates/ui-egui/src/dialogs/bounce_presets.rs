use serde_json::json;
use soundcraft_engine::cmd::{BouncePreset, bounce_preset_names};

/// Returns whether Enter was used by the preset name field, so it does not also start a bounce.
pub(super) fn controls(
    ui: &mut egui::Ui,
    app: &mut crate::SoundApp,
    draft: &mut BouncePreset,
    name: &mut String,
    can_store: bool,
    enter: bool,
) -> bool {
    let names = bounce_preset_names(app.engine.session());
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!names.is_empty(), |ui| {
            ui.menu_button(crate::localization::text("Recall Bounce Preset"), |ui| {
                for preset in &names {
                    if ui.button(preset).clicked()
                        && let Ok(result) = app.run("session.bounce_preset_recall", json!({"name": preset}))
                        && let Ok(settings) = serde_json::from_value(result["settings"].clone())
                    {
                        *draft = settings;
                        *name = preset.clone();
                        app.ui.status = crate::localized_format!("Recalled bounce preset {name}", name = preset);
                        ui.close();
                    }
                }
            });
        });
        let prompt = crate::localization::text("Bounce Preset Name");
        let input = egui::TextEdit::singleline(name).hint_text(prompt).desired_width(135.0).char_limit(soundcraft_model::MAX_NAME_CHARS);
        let input = crate::widgets::named_text_field(ui.add(input), prompt);
        let name = name.trim();
        let save_with_enter = enter && (input.has_focus() || input.lost_focus());
        let replace = names.iter().any(|preset| preset == name);
        let action = if replace { "Update Bounce Preset" } else { "Save Bounce Preset" };
        let enabled = can_store && !name.is_empty() && !name.chars().any(char::is_control);
        let save = ui.add_enabled(enabled, egui::Button::new(crate::localization::text(action))).clicked();
        if enabled
            && (save || save_with_enter)
            && app.run("session.bounce_preset_save", json!({"name": name, "settings": draft, "replace": replace})).is_ok()
        {
            app.ui.status = crate::localized_format!("Saved bounce preset {name}", name = name);
        }
        save_with_enter
    })
    .inner
}
