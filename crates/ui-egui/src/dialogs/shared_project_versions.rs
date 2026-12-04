use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_engine::shared_project::{Revision, current_cache_status, list_revisions};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct SharedProjectVersions {
    cache: Option<(PathBuf, String)>,
    active: Option<String>,
    name: String,
    revisions: Vec<Revision>,
    problem: Option<String>,
}

impl SharedProjectVersions {
    pub(super) fn new(engine: &Engine) -> Self {
        let mut form = Self { cache: None, active: None, name: String::new(), revisions: Vec::new(), problem: None };
        match current_cache_status(engine) {
            Ok(Some(status)) => {
                if let Some(root) = status.working_path.as_deref().and_then(|path| path.ancestors().nth(3)) {
                    form.cache = Some((root.to_owned(), status.entry.id));
                    form.active = status.revision_id;
                    form.refresh();
                }
            }
            Ok(None) => {}
            Err(error) => form.problem = Some(crate::localization::error_text(&error.to_string())),
        }
        form
    }

    fn refresh(&mut self) {
        if let Some((root, id)) = &self.cache {
            match list_revisions(root, id) {
                Ok(revisions) => {
                    self.revisions = revisions;
                    self.problem = None;
                }
                Err(error) => {
                    self.revisions.clear();
                    self.problem = Some(crate::localization::error_text(&error.to_string()));
                }
            }
        }
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> (bool, Option<(String, Value)>) {
        if self.cache.is_none() {
            ui.label(text("Open a shared project to manage its versions."));
        }
        if let Some(problem) = &self.problem {
            ui.label(problem);
        }
        self.save_form(app, ui);
        let mut restore = None;
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            for revision in &self.revisions {
                ui.push_id(&revision.id, |ui| {
                    ui.horizontal(|ui| {
                        let label = crate::localized_format!("Restore {}", revision.name);
                        if ui.button(label).clicked() {
                            restore = Some(revision.id.clone());
                        }
                        if self.active.as_deref() == Some(&revision.id) {
                            ui.label(text("Active Version"));
                        }
                    });
                });
            }
        });
        if let (Some(revision), Some((root, id))) = (restore, &self.cache) {
            return (false, Some(("shared_project.restore_revision".into(), json!({"cache_root":root,"id":id,"revision":revision}))));
        }
        (!ui.button(text("Close")).clicked(), None)
    }

    fn save_form(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        let Some((root, id)) = self.cache.clone() else { return };
        ui.horizontal(|ui| {
            let label = text("Version Name");
            crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.name).hint_text(label).desired_width(225.0)), label);
            let enabled = !self.name.trim().is_empty();
            if ui.add_enabled(enabled, egui::Button::new(text("Save Named Version"))).clicked() {
                match app.run("shared_project.save_revision", json!({"cache_root":root,"id":id,"name":self.name.trim()})) {
                    Ok(value) => {
                        if let Some(name) = value["revision"]["name"].as_str() {
                            app.ui.status = crate::localized_format!("Saved version {}", name);
                        }
                        self.name.clear();
                        self.refresh();
                    }
                    Err(error) => self.problem = Some(crate::localization::error_text(&error)),
                }
            }
        });
    }
}
