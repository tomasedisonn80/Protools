use super::{Host, WorkspaceSearch};
use crate::localization::{error_text, text};
use std::path::{Path, PathBuf};

const MAX_LIBRARY_ROOTS: usize = 128;

pub(super) fn menu(ui: &mut egui::Ui, host: &mut Host<'_>, location: &Path, search: &mut WorkspaceSearch) {
    ui.menu_button(text("Sound Library"), |ui| {
        if ui.checkbox(&mut search.library, text("Search Sound Library")).changed() && search.library {
            search.catalog = false;
        }
        if let Some(pick) = &host.services.pick_folder {
            let add = ui.add_enabled(host.library_roots.len() < MAX_LIBRARY_ROOTS, egui::Button::new(text("Add Library Folder…")));
            if add.clicked()
                && let Some(picked) = pick(location)
            {
                match checked_folder(&picked) {
                    Ok(folder) => {
                        host.library_roots.insert(folder);
                        ui.close();
                    }
                    Err(error) => *host.status = error_text(&error),
                }
            }
        }
        if host.library_roots.is_empty() {
            ui.label(text("No library folders registered."));
            return;
        }
        ui.separator();
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            let mut removed = None;
            for folder in host.library_roots.iter() {
                let path = folder.to_string_lossy();
                ui.push_id(folder, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(path.as_ref());
                        let name = crate::localized_format!("Remove library folder {path}", path = path);
                        if ui.small_button("×").accessible_name(&name).on_hover_text(&name).clicked() {
                            removed = Some(folder.clone());
                        }
                    });
                });
            }
            if let Some(removed) = removed {
                host.library_roots.remove(&removed);
            }
        });
    });
}

pub(super) fn checked_folder(path: &Path) -> Result<PathBuf, String> {
    soundcraft_engine::file_access::check_read(path)?;
    let folder = std::fs::canonicalize(path).map_err(|error| error.to_string())?;
    soundcraft_engine::file_access::check_read(&folder)?;
    if !folder.is_dir() {
        return Err(text("Choose an existing folder.").into());
    }
    Ok(folder)
}
