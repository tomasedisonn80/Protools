use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_engine::shared_project::{Checkpoint, current_cache_status, list_checkpoints, list_revisions};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct SharedProjectCheckpoints {
    cache: Option<(PathBuf, String)>,
    active: Option<String>,
    checkpoints: Vec<Checkpoint>,
    versions: BTreeMap<String, String>,
    all_versions: bool,
    milestone: String,
    problem: Option<String>,
}

impl SharedProjectCheckpoints {
    pub(super) fn new(engine: &Engine) -> Self {
        let mut form = Self::default();
        match current_cache_status(engine) {
            Ok(Some(status)) => {
                if let Some(root) = status.working_path.as_deref().and_then(|path| path.ancestors().nth(3)) {
                    form.versions =
                        list_revisions(root, &status.entry.id).unwrap_or_default().into_iter().map(|version| (version.id, version.name)).collect();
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
            match list_checkpoints(root, id) {
                Ok(checkpoints) => {
                    self.checkpoints = checkpoints;
                    self.problem = None;
                }
                Err(error) => self.problem = Some(crate::localization::error_text(&error.to_string())),
            }
        }
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> (bool, Option<(String, Value)>) {
        if let Some(problem) = &self.problem {
            ui.label(problem);
        }
        let Some((root, id)) = self.cache.clone() else {
            ui.label(text("Open a shared project to manage its checkpoints."));
            return (!ui.button(text("Close")).clicked(), None);
        };
        if self.active.is_some() {
            self.active_version_actions(app, ui);
            ui.checkbox(&mut self.all_versions, text("Show All Versions"));
        }
        let mut restore = None;
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            for (version, checkpoints) in self.by_version() {
                let label = self
                    .versions
                    .get(version)
                    .cloned()
                    .unwrap_or_else(|| crate::localized_format!("Version {}", version.get(4..12).unwrap_or(version)));
                ui.label(label);
                for checkpoint in checkpoints {
                    let label = checkpoint_label(checkpoint);
                    if ui.push_id(&checkpoint.id, |ui| ui.button(label).clicked()).inner {
                        restore = Some(checkpoint.id.clone());
                    }
                }
            }
        });
        if let Some(checkpoint) = restore {
            return (false, Some(("shared_project.restore_checkpoint".into(), json!({"cache_root":root,"id":id,"checkpoint":checkpoint}))));
        }
        (!ui.button(text("Close")).clicked(), None)
    }

    fn by_version(&self) -> BTreeMap<&str, Vec<&Checkpoint>> {
        let mut versions: BTreeMap<&str, Vec<_>> = BTreeMap::new();
        for checkpoint in &self.checkpoints {
            if self.active.is_none() || self.all_versions || self.active.as_ref() == Some(&checkpoint.revision_id) {
                versions.entry(&checkpoint.revision_id).or_default().push(checkpoint);
            }
        }
        versions
    }

    fn active_version_actions(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        let name = text("Milestone Name");
        crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.milestone).char_limit(96).desired_width(260.0)), name);
        if ui.add_enabled(!self.milestone.trim().is_empty(), egui::Button::new(text("Save Version Milestone"))).clicked() {
            match app.run("shared_project.save_checkpoint", json!({"name":self.milestone.trim()})) {
                Ok(_) => {
                    app.ui.status = crate::localized_format!("Saved milestone {}", self.milestone.trim());
                    self.milestone.clear();
                    self.refresh();
                }
                Err(error) => self.problem = Some(crate::localization::error_text(&error)),
            }
        }
        let limit = app.ui.historical_checkpoints.keep_backups;
        ui.label(crate::localized_format!("Keep {} automatic checkpoints for this version.", limit));
        if ui.button(text("Apply Automatic Retention")).clicked() {
            match app.run("shared_project.apply_checkpoint_retention", json!({"keep":limit})) {
                Ok(report) => {
                    app.ui.status = crate::localized_format!("Expired {} automatic checkpoint(s)", report["removed"].as_u64().unwrap_or_default());
                    self.refresh();
                }
                Err(error) => self.problem = Some(crate::localization::error_text(&error)),
            }
        }
    }
}

fn checkpoint_label(checkpoint: &Checkpoint) -> String {
    if let Some(name) = &checkpoint.name {
        return crate::localized_format!("Restore Milestone {}", name);
    }
    let stamp = i64::try_from(checkpoint.created_at)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_micros)
        .map(|date| date.format("%Y-%m-%d %H:%M:%S%.3f UTC").to_string())
        .unwrap_or_else(|| text("Unknown").into());
    crate::localized_format!("Restore Automatic Checkpoint {}", stamp)
}

pub(super) fn report(app: &mut SoundApp, value: &Value) {
    app.ui.status = if let Some(name) = value["checkpoint"]["name"].as_str() {
        crate::localized_format!("Restored milestone {}", name)
    } else {
        text("Restored automatic checkpoint.").into()
    };
}
