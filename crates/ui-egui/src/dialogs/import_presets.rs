use crate::{SoundApp, localization::text};
use serde_json::{Value, json};

#[derive(Debug, Clone, Default)]
pub struct ImportPresets {
    paths: Vec<String>,
    path: String,
}

impl ImportPresets {
    pub(super) fn show(&mut self, app: &mut SoundApp, ui: &mut egui::Ui, enter: bool) -> Option<Value> {
        ui.horizontal(|ui| {
            crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(335.0)), text("Preset path"));
            if ui.add_enabled(!self.path.trim().is_empty(), egui::Button::new(text("Add Path"))).clicked() {
                self.paths.push(std::mem::take(&mut self.path));
            }
            if let Some(pick) = &app.services.pick_open_many
                && ui.button(text("Browse…")).clicked()
            {
                for path in pick("track.import_presets") {
                    match super::unicode(&path) {
                        Ok(path) => self.paths.push(path.to_owned()),
                        Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                    }
                }
            }
        });
        let mut remove = None;
        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            for (index, path) in self.paths.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(path);
                    if ui.button(text("Remove")).accessible_name(&crate::localized_format!("Remove {}", path)).clicked() {
                        remove = Some(index);
                    }
                });
            }
        });
        if let Some(index) = remove {
            self.paths.remove(index);
        }
        super::buttons_enabled(ui, "Import", enter, !self.paths.is_empty()).then(|| json!({"paths": self.paths}))
    }
}
