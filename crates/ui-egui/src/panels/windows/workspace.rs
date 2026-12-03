use crate::{SoundApp, localization::text};
use egui::vec2;
use soundcraft_model::SESSION_EXTENSION;
use std::path::{Path, PathBuf};

mod favorites;
mod preview;
mod search;
pub(crate) use preview::WorkspacePreview;
pub(crate) use search::WorkspaceSearch;

#[derive(Clone)]
struct WorkspaceReveal {
    path: PathBuf,
    scroll: bool,
}

pub(crate) fn reveal_source_folder(app: &mut SoundApp, ctx: &egui::Context, source: soundcraft_model::SourceId) -> Result<(), String> {
    let path = soundcraft_engine::io::audio_source_file(&app.engine, source)?;
    let folder = path.parent().ok_or_else(|| "Audio source has no parent folder".to_string())?;
    soundcraft_engine::file_access::check_read(folder)?;
    app.ui.workspace_dir = crate::dialogs::unicode(folder).map_err(|error| error.to_string())?.to_owned();
    app.workspace_search.set_preset_mode(false);
    app.workspace_search.clear();
    app.workspace_preview.folder_changed(&app.ui.workspace_dir, app.player.as_ref());
    app.workspace_preview.select(&path);
    app.ui.show_workspace = true;
    favorites::clear_notice(ctx);
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("workspace_reveal"), WorkspaceReveal { path, scroll: true }));
    Ok(())
}

fn workspace_entries(dir: &str, revealed: Option<&Path>) -> Vec<(PathBuf, String, bool)> {
    if soundcraft_engine::file_access::check_read(dir).is_err() {
        return Vec::new();
    }
    // Names stay paths: a name that is not valid Unicode is shown lossily, and opening it says so.
    let mut entries: Vec<(PathBuf, String, bool)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let path = e.path();
                    let name = e.file_name().to_string_lossy().into_owned();
                    if soundcraft_engine::file_access::check_read(&path).is_err() {
                        return None;
                    }
                    if revealed == Some(path.as_path()) {
                        return Some((path, name, false));
                    }
                    if name.starts_with('.') {
                        return None;
                    }
                    let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
                    let ext = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
                    (is_dir || craft_audio::DECODE_EXTENSIONS.contains(&ext.as_str()) || ["mid", "midi", SESSION_EXTENSION].contains(&ext.as_str()))
                        .then_some((path, name, is_dir))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    entries
}

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_workspace;
    if !open {
        app.workspace_search.clear();
        app.workspace_preview.stop(app.player.as_ref());
        return;
    }
    let reveal_key = egui::Id::unique("workspace_reveal");
    let reveal = ctx.data(|data| data.get_temp::<WorkspaceReveal>(reveal_key));
    egui::Window::new(crate::localization::text("Workspace"))
        .id(egui::Id::unique("Workspace"))
        .open(&mut open)
        .default_size(vec2(460.0, 420.0))
        .show(ctx, |ui| {
            let dir = choose_folder(app, ui);
            ui.separator();
            if !cfg!(target_arch = "wasm32") {
                if app.workspace_search.presets {
                    app.workspace_preview.stop(app.player.as_ref());
                    show_preset_search(app, ui, &dir);
                    return;
                }
                app.workspace_preview.folder_changed(&dir, app.player.as_ref());
                app.workspace_preview.controls(ui, app.player.as_ref());
                search_field(app, ui, &dir);
                if app.workspace_search.requested() {
                    if let Some((path, open)) = search_results(ui, &app.workspace_search, app.workspace_preview.selected.as_deref()) {
                        app.workspace_preview.select(&path);
                        if open {
                            open_entry(app, &path);
                        }
                    }
                    return;
                }
            }
            let entries = workspace_entries(&dir, reveal.as_ref().map(|target| target.path.as_path()));
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (index, (path, name, is_dir)) in entries.into_iter().enumerate() {
                    let revealed = reveal.as_ref().is_some_and(|target| target.path == path);
                    let selected = app.workspace_preview.selected.as_deref().map_or(revealed, |selected| selected == path.as_path());
                    if index >= 2000 && !revealed {
                        continue;
                    }
                    let label = if is_dir { format!("📁 {name}") } else { format!("🔊 {name}") };
                    let r = ui.selectable_label(selected, label);
                    if revealed && let Some(WorkspaceReveal { scroll: true, .. }) = &reveal {
                        r.scroll_to_me(Some(egui::Align::Center));
                        ctx.data_mut(|data| data.insert_temp(reveal_key, WorkspaceReveal { path: path.clone(), scroll: false }));
                    }
                    if r.clicked() && !is_dir {
                        app.workspace_preview.select(&path);
                    }
                    if r.double_clicked() {
                        if is_dir {
                            // The folder is kept as text in the preferences.
                            match crate::dialogs::unicode(&path) {
                                Ok(p) => {
                                    app.ui.workspace_dir = p.to_owned();
                                    favorites::clear_notice(ctx);
                                }
                                Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
                            }
                        } else {
                            open_entry(app, &path);
                        }
                    }
                }
            });
            ui.label(
                egui::RichText::new(crate::localization::text("Double-click to import audio/MIDI at the insertion point or open a session.")).small(),
            );
        });
    if !open {
        app.workspace_search.clear();
        app.workspace_preview.stop(app.player.as_ref());
    }
    app.ui.show_workspace = open;
}

fn choose_folder(app: &mut SoundApp, ui: &mut egui::Ui) -> String {
    let mut dir = if app.ui.workspace_dir.is_empty() { std::env::var("HOME").unwrap_or_else(|_| ".".into()) } else { app.ui.workspace_dir.clone() };
    ui.horizontal(|ui| {
        let parent = ui.button("⬆").accessible_name(text("Parent folder")).on_hover_text(text("Parent folder"));
        let chosen = if parent.clicked() {
            Path::new(&dir).parent().filter(|path| !path.as_os_str().is_empty()).map(Path::to_owned)
        } else {
            app.services.pick_folder.as_ref().and_then(|pick| ui.button(text("Choose Folder…")).clicked().then(|| pick(Path::new(&dir))).flatten())
        };
        if let Some(path) = chosen {
            let chosen =
                soundcraft_engine::file_access::check_read(&path).and_then(|()| crate::dialogs::unicode(&path).map_err(|error| error.to_string()));
            match chosen {
                Ok(chosen) => {
                    dir = chosen.to_owned();
                    app.ui.workspace_dir = dir.clone();
                    favorites::clear_notice(ui.ctx());
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error),
            }
        }
        if let Some(chosen) = favorites::menu(ui, &mut app.ui.workspace_favorite_folders, &dir) {
            dir = chosen;
            app.ui.workspace_dir.clone_from(&dir);
        }
        ui.label(egui::RichText::new(&dir).small());
    });
    favorites::show_notice(ui);
    dir
}

fn show_preset_search(app: &mut SoundApp, ui: &mut egui::Ui, dir: &str) {
    search_field(app, ui, dir);
    let search = &mut app.workspace_search;
    if search.query.trim().is_empty() {
        ui.label(text("Enter a tag to find saved track presets in this folder and its subfolders."));
        return;
    }
    if let Some((path, open)) = search_results(ui, search, search.selected_preset.as_deref()) {
        search.selected_preset = Some(path.clone());
        if open {
            match crate::dialogs::unicode(&path) {
                Ok(path) => {
                    let _ = app.run("track.import_presets", serde_json::json!({"paths": [path]}));
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    }
}

fn search_field(app: &mut SoundApp, ui: &mut egui::Ui, root: &str) {
    let search = &mut app.workspace_search;
    let filter_changed = !search.presets
        && ui
            .horizontal(|ui| {
                let stereo = ui.checkbox(&mut search.stereo_only, text("Stereo only")).changed();
                let label = ui.label(text("Sample rate (Hz)"));
                let rate =
                    ui.add(egui::TextEdit::singleline(&mut search.sample_rate).hint_text(text("Any")).desired_width(80.0)).labelled_by(label.id);
                stereo || rate.changed()
            })
            .inner;
    ui.horizontal(|ui| {
        let label = ui.label(text(if search.presets { "Search preset tags" } else { "Search filenames" }));
        let field = ui.add(egui::TextEdit::singleline(&mut search.query).desired_width(210.0)).labelled_by(label.id);
        search.update(root, field.changed() || filter_changed, ui.ctx());
        if search.busy() && ui.button(text("Cancel Search")).clicked() {
            search.cancel();
        }
    });
}

fn search_results(ui: &mut egui::Ui, search: &WorkspaceSearch, selected: Option<&Path>) -> Option<(PathBuf, bool)> {
    let Some(report) = &search.result else {
        ui.label(text(if search.busy() { "Searching folders…" } else { "Search cancelled" }));
        return None;
    };
    let report = match report {
        Ok(report) => report,
        Err(error) => {
            ui.label(crate::localization::error_text(error));
            return None;
        }
    };
    if report.paths.is_empty() {
        ui.label(text(if search.presets { "No matching track presets." } else { "No matching media files." }));
    }
    if report.skipped > 0 {
        ui.label(text("Some files or folders could not be read."));
    }
    if report.limited {
        ui.label(text(if search.presets {
            "Search limit reached. Choose a smaller folder."
        } else {
            "Search limit reached. Narrow the filename or choose a smaller folder."
        }));
    }
    let root = std::path::absolute(&search.root).ok();
    let mut open = None;
    let row_height = ui.spacing().interact_size.y;
    let count = report.paths.len() + report.metadata_unavailable.len();
    egui::ScrollArea::vertical().id_salt("workspace-search-results").show_rows(ui, row_height, count, |ui, rows| {
        for index in rows {
            let unavailable = index >= report.paths.len();
            let path = if unavailable { &report.metadata_unavailable[index - report.paths.len()] } else { &report.paths[index] };
            let relative = root.as_ref().and_then(|root| path.strip_prefix(root).ok()).unwrap_or(path);
            if unavailable {
                ui.label(crate::localized_format!("{} · Metadata unavailable", relative.display())).on_hover_text(path.to_string_lossy());
                continue;
            }
            let row = ui.selectable_label(selected == Some(path.as_path()), relative.to_string_lossy()).on_hover_text(path.to_string_lossy());
            if row.clicked() || row.double_clicked() {
                open = Some((path.clone(), row.double_clicked()));
            }
        }
    });
    open
}

fn open_entry(app: &mut SoundApp, path: &Path) {
    match soundcraft_engine::file_access::check_read(path) {
        Ok(()) => crate::dialogs::open_path(app, path),
        Err(error) => app.ui.status = crate::localization::error_text(&error),
    }
}
