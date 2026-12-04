use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SharedProjectTransfer {
    create: bool,
    name: String,
    directory: String,
    cache: Option<String>,
}

impl SharedProjectTransfer {
    pub(super) fn new(engine: &Engine, create: bool) -> Self {
        let name = soundcraft_engine::io::sanitize_name(&engine.session().name);
        Self { create, name, directory: String::new(), cache: None }
    }

    pub(super) fn dialog_name(&self) -> &'static str {
        if self.create { "save_shared_project" } else { "export_standalone_copy" }
    }

    pub(super) fn title(&self) -> &'static str {
        if self.create { "Save as Shared Project" } else { "Export Standalone Copy" }
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> (bool, Option<(String, Value)>) {
        let name_label = text("Project Name");
        ui.label(name_label);
        crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.name).desired_width(285.0)), name_label);
        if self.create {
            choose_folder(app, ui, &mut self.directory, text("Shared Project Folder"), text("Choose Share Folder…"));
            let cache = self.cache.get_or_insert_with(|| app.ui.shared_project_cache_root.clone().unwrap_or_default());
            choose_folder(app, ui, cache, text("Shared Project Cache Folder"), text("Choose Cache Folder…"));
        } else {
            choose_folder(app, ui, &mut self.directory, text("Standalone Copy Folder"), text("Choose Export Folder…"));
        }
        let ready = !self.name.trim().is_empty()
            && Path::new(self.directory.trim()).is_absolute()
            && self.cache.as_ref().is_none_or(|cache| Path::new(cache.trim()).is_absolute());
        let label = if self.create { text("Save Shared Project") } else { text("Export Standalone Copy") };
        if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
            let name = self.name.trim();
            let directory = self.directory.trim();
            let action = match &self.cache {
                Some(cache) => ("shared_project.create".into(), json!({"share_root":directory,"cache_root":cache.trim(),"name":name})),
                None => ("shared_project.export_local".into(), json!({"directory":directory,"name":name})),
            };
            return (false, Some(action));
        }
        (!ui.button(text("Cancel")).clicked(), None)
    }
}

fn choose_folder(app: &mut SoundApp, ui: &mut Ui, path: &mut String, label: &str, choice: &str) {
    ui.label(label);
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(ui.add(TextEdit::singleline(path).desired_width(285.0)), label);
        if let Some(pick) = &app.services.pick_folder
            && ui.button(choice).clicked()
            && let Some(directory) = pick(Path::new(path))
        {
            match super::unicode(&directory) {
                Ok(directory) => *path = directory.into(),
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    });
}
