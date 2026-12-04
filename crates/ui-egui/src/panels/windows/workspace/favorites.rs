//! Machine-local saved Workspace locations.

use crate::{WorkspaceAssetFavorites, localization::text};
use soundcraft_engine::{file_access, io::WorkspaceMatches};
use std::path::Path;

fn folder_is_available(path: &str) -> bool {
    soundcraft_engine::file_access::check_read(path).is_ok() && std::fs::metadata(path).is_ok_and(|folder| folder.is_dir())
}

pub(super) fn menu(ui: &mut egui::Ui, folders: &mut Vec<String>, dir: &str, notice: &mut Option<String>) -> Option<String> {
    let mut chosen = None;
    ui.menu_button(text("Favorite Folders"), |ui| {
        let current = std::path::absolute(Path::new(dir)).ok().and_then(|path| path.into_os_string().into_string().ok());
        let add = current.as_ref().is_some_and(|path| !folders.contains(path));
        if ui.add_enabled(add, egui::Button::new(text("Add Current Folder to Favorites"))).clicked()
            && let Some(path) = current
        {
            if folder_is_available(&path) {
                folders.push(path);
                *notice = None;
                ui.close();
            } else {
                *notice = Some(unavailable(&path));
            }
        }
        if folders.is_empty() {
            ui.label(text("No favorite folders."));
            return;
        }
        ui.separator();
        let mut remove = None;
        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
            for (index, path) in folders.iter().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button(path).clicked() {
                            if folder_is_available(path) {
                                *notice = None;
                                chosen = Some(path.clone());
                                ui.close();
                            } else {
                                *notice = Some(unavailable(path));
                            }
                        }
                        let label = crate::localized_format!("Remove favorite {}", path);
                        if ui.small_button("×").accessible_name(&label).on_hover_text(&label).clicked() {
                            remove = Some(index);
                        }
                    });
                });
            }
        });
        if let Some(index) = remove {
            folders.remove(index);
            *notice = None;
        }
    });
    chosen
}

fn unavailable(path: &str) -> String {
    crate::localized_format!("Could not open favorite folder {}", path)
}

impl WorkspaceAssetFavorites {
    pub(super) fn contains(&self, path: &Path) -> bool {
        if path.is_absolute() { self.assets.contains(path) } else { std::path::absolute(path).is_ok_and(|path| self.assets.contains(&path)) }
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn filter_for(&self, library: &Path) -> Option<&Self> {
        std::path::absolute(library).ok().filter(|root| self.libraries.contains(root)).map(|_| self)
    }

    pub(super) fn filter_control(&mut self, ui: &mut egui::Ui, library: &Path) {
        let Ok(root) = std::path::absolute(library) else { return };
        let mut filtered = self.libraries.contains(&root);
        if ui.checkbox(&mut filtered, text("Favorites Only")).changed() {
            if filtered {
                self.libraries.insert(root);
            } else {
                self.libraries.remove(&root);
            }
        }
    }

    pub(super) fn asset_control(&mut self, ui: &mut egui::Ui, selected: Option<&Path>) {
        let path =
            selected.and_then(|path| std::path::absolute(path).ok()).filter(|path| path.to_str().is_some() && file_access::check_read(path).is_ok());
        let favorite = path.as_ref().is_some_and(|path| self.assets.contains(path));
        let button = ui.add_enabled(path.is_some(), egui::Button::selectable(favorite, text("Favorite File")));
        if button.on_hover_text(text("Mark the selected Workspace file as a favorite.")).clicked()
            && let Some(path) = path
        {
            if favorite {
                self.assets.remove(&path);
            } else {
                self.assets.insert(path);
            }
            self.revision = self.revision.wrapping_add(1);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn filter_matches(&self, report: &WorkspaceMatches) -> WorkspaceMatches {
        let retain = |paths: &[std::path::PathBuf]| paths.iter().filter(|path| self.contains(path)).cloned().collect();
        WorkspaceMatches {
            paths: retain(&report.paths),
            offline: retain(&report.offline),
            metadata_unavailable: retain(&report.metadata_unavailable),
            skipped: report.skipped,
            limited: report.limited,
        }
    }
}
