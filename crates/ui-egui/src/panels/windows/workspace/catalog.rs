use super::{files::file_row, row_opened};
use crate::{
    Services,
    localization::{error_text, text},
};
use serde_json::{Value, json};
use soundcraft_engine::{Engine, file_access, io::WorkspaceCatalog};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct CatalogPane {
    document: Option<(PathBuf, WorkspaceCatalog)>,
    pub(super) showing: bool,
    selected: Option<u64>,
    notice: Option<Result<&'static str, String>>,
}

pub(super) struct CatalogSelection {
    pub(super) path: PathBuf,
    pub(super) open: bool,
}

impl CatalogPane {
    pub(super) fn menu(&mut self, ui: &mut egui::Ui, services: &Services, folder: &Path, files: &BTreeSet<PathBuf>) {
        ui.menu_button(text("Catalog"), |ui| {
            if let Some(pick) = &services.pick_save
                && ui.button(text("New Catalog…")).clicked()
            {
                if let Some(path) = pick("workspace.catalog_create", &folder.join("Media Catalog.json")) {
                    let name = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_owned();
                    self.load("workspace.catalog_create", path, json!({"name": name}), false);
                }
                ui.close();
            }
            if let Some(pick) = &services.pick_open
                && ui.button(text("Open Catalog…")).clicked()
            {
                if let Some(path) = pick("workspace.catalog_open", &["json"]) {
                    self.load("workspace.catalog_open", path, json!({}), true);
                }
                ui.close();
            }
            if self.document.is_some() {
                if ui.button(text(if self.showing { "Browse Files" } else { "Show Catalog" })).clicked() {
                    self.showing = !self.showing;
                    self.notice = None;
                    ui.close();
                }
                if !self.showing && ui.add_enabled(!files.is_empty(), egui::Button::new(text("Add Selected Files to Catalog"))).clicked() {
                    match serde_json::to_value(files) {
                        Ok(files) => {
                            self.edit(json!({"operation": "add", "files": files}), "Selected files added to catalog.");
                        }
                        Err(error) => self.notice = Some(Err(error.to_string())),
                    }
                    ui.close();
                }
                if ui.button(text("Close Catalog")).clicked() {
                    *self = Self::default();
                    ui.close();
                }
            }
        });
    }

    pub(super) fn status(&self, ui: &mut egui::Ui) {
        if let Some(notice) = &self.notice {
            let response = ui.label(match notice {
                Ok(label) => text(label).into(),
                Err(error) => error_text(error),
            });
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui) -> Option<CatalogSelection> {
        let (_, catalog) = self.document.as_ref()?;
        ui.heading(&catalog.name);
        let remove = ui.add_enabled(self.selected.is_some(), egui::Button::new(text("Remove Catalog Entry"))).clicked();
        if remove && let Some(id) = self.selected {
            if self.edit(json!({"operation": "remove", "asset": id}), "Reference removed from catalog.") {
                self.selected = None;
            }
            return None;
        }
        if catalog.assets.is_empty() {
            ui.label(text("This catalog has no media references."));
        }
        let mut result = None;
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("catalog-entries").show_rows(ui, row_height, catalog.assets.len(), |ui, rows| {
            for index in rows {
                let asset = &catalog.assets[index];
                let path = asset.path.as_path();
                if file_access::check_read(path).is_err() {
                    continue;
                }
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if !path.metadata().is_ok_and(|info| info.is_file()) {
                    ui.label(crate::localized_format!("{} · Offline", name)).on_hover_text(path.to_string_lossy());
                    continue;
                }
                let row =
                    ui.push_id(asset.id, |ui| file_row(ui, self.selected == Some(asset.id), name, path)).inner.on_hover_text(path.to_string_lossy());
                let open = row_opened(ui, &row);
                if row.clicked() || open {
                    self.selected = Some(asset.id);
                    result = Some(CatalogSelection { path: path.to_owned(), open });
                }
            }
        });
        result
    }

    fn load(&mut self, command: &str, path: PathBuf, params: Value, showing: bool) {
        match execute(command, &path, params) {
            Ok(catalog) => {
                self.document = Some((path, catalog));
                self.showing = showing;
                self.selected = None;
                self.notice = Some(Ok(if showing { "Catalog opened." } else { "Catalog created." }));
            }
            Err(error) => self.notice = Some(Err(error)),
        }
    }

    fn edit(&mut self, edit: Value, success: &'static str) -> bool {
        let Some((path, catalog)) = &mut self.document else { return false };
        match execute("workspace.catalog_edit", path, json!({"edit": edit})) {
            Ok(updated) => {
                *catalog = updated;
                self.notice = Some(Ok(success));
                true
            }
            Err(error) => {
                self.notice = Some(Err(error));
                false
            }
        }
    }
}

fn execute(command: &str, path: &Path, mut params: Value) -> Result<WorkspaceCatalog, String> {
    params["path"] = json!(crate::dialogs::unicode(path).map_err(|error| error.to_string())?);
    let result = Engine::default().execute(command, &params).map_err(|error| error.to_string())?;
    serde_json::from_value(result).map_err(|error| error.to_string())
}
