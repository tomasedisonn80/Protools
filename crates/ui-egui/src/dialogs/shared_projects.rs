use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_engine::shared_project::{CacheEntry, CacheStatus, OpenMode, cache_entries, current_cache_status};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SharedProjects {
    root: String,
    source: String,
    entries: Vec<CacheEntry>,
    status: Option<CacheStatus>,
    initialize: bool,
}

impl SharedProjects {
    pub(super) fn new(engine: &Engine) -> Self {
        let status = current_cache_status(engine).ok().flatten();
        let root = status
            .as_ref()
            .and_then(|status| status.working_path.as_deref())
            .and_then(|path| path.ancestors().nth(3))
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let entries = if root.is_empty() { Vec::new() } else { cache_entries(Path::new(&root)).unwrap_or_default() };
        Self { root, source: String::new(), entries, status, initialize: true }
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> (bool, Option<(String, Value)>) {
        if std::mem::take(&mut self.initialize)
            && let Some(root) = &app.ui.shared_project_cache_root
        {
            self.root.clone_from(root);
            self.entries.clear();
            match cache_entries(Path::new(root)) {
                Ok(entries) => self.entries = entries,
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
        if let Some(status) = &self.status {
            ui.label(status_text(&status.entry.name, status.mode, status.entry.synchronized_at));
        }
        self.cache_path(app, ui);
        self.source_path(app, ui);
        let ready = Path::new(self.root.trim()).is_absolute() && Path::new(self.source.trim()).is_absolute();
        if ui.add_enabled(ready, egui::Button::new(text("Synchronize and Open"))).clicked() {
            return (false, Some(("shared_project.open".into(), json!({"cache_root":self.root.trim(),"source":self.source.trim()}))));
        }
        let mut offline = None;
        if !self.entries.is_empty() {
            ui.label(text("Cached Shared Projects"));
            egui::ScrollArea::vertical().max_height(230.0).show(ui, |ui| {
                for entry in &self.entries {
                    ui.push_id(&entry.id, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(&entry.name);
                            let label = crate::localized_format!("Open {} Offline", entry.name);
                            if ui.button(label).clicked() {
                                offline = Some(entry.id.clone());
                            }
                        });
                    });
                }
            });
        }
        if let Some(id) = offline {
            return (false, Some(("shared_project.open".into(), json!({"cache_root":self.root.trim(),"id":id,"offline":true}))));
        }
        (!ui.button(text("Close")).clicked(), None)
    }

    fn cache_path(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        let mut reload = false;
        ui.horizontal(|ui| {
            let label = text("Shared Project Cache Folder");
            let response = crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.root).desired_width(275.0)), label);
            if response.changed() {
                self.entries.clear();
            }
            if response.lost_focus() && Path::new(self.root.trim()).is_absolute() {
                reload = true;
            }
            if let Some(pick) = &app.services.pick_folder
                && ui.button(text("Choose Cache Folder…")).clicked()
                && let Some(root) = pick(Path::new(&self.root))
            {
                match super::unicode(&root) {
                    Ok(root) => {
                        self.root = root.into();
                        reload = true;
                    }
                    Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                }
            }
        });
        if reload {
            match cache_entries(Path::new(self.root.trim())) {
                Ok(entries) => self.entries = entries,
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    }

    fn source_path(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let label = text("Shared Project File");
            crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.source).desired_width(275.0)), label);
            if let Some(pick) = &app.services.pick_open
                && ui.button(text("Choose Shared Project…")).clicked()
                && let Some(path) = pick("shared_project.open", &["scraft"])
            {
                match super::unicode(&path) {
                    Ok(path) => self.source = path.into(),
                    Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                }
            }
        });
    }
}

pub(super) fn status_text(name: &str, mode: Option<OpenMode>, synchronized_at: u64) -> String {
    let time = i64::try_from(synchronized_at)
        .ok()
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map(|time| time.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| text("Unknown").into());
    match mode {
        Some(OpenMode::Offline) => crate::localized_format!("Opened {} offline · Last synchronized {}", name, time),
        _ => crate::localized_format!("{} · Last synchronized {}", name, time),
    }
}

pub(crate) fn report(app: &mut SoundApp, result: &Value) {
    if let Some(name) = result["revision"]["name"].as_str() {
        app.ui.status = crate::localized_format!("Restored version {}", name);
    } else if let Ok(status) = serde_json::from_value::<CacheStatus>(result.clone()) {
        app.ui.status = status_text(&status.entry.name, status.mode, status.entry.synchronized_at);
    }
}
