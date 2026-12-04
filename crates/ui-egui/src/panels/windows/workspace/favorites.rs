//! Machine-local saved Workspace locations.

use crate::localization::text;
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
