use crate::{SoundApp, localization::text};
use egui::vec2;
use std::path::{Path, PathBuf};

mod directory;
mod favorites;
mod files;
mod folder_creation;
mod indexing;
mod inspection;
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

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_workspace;
    if !open {
        app.workspace_search.clear();
        app.workspace_preview.close(app.player.as_ref());
        return;
    }
    let reveal_key = egui::Id::unique("workspace_reveal");
    let reveal = ctx.data(|data| data.get_temp::<WorkspaceReveal>(reveal_key));
    egui::Window::new(crate::localization::text("Workspace"))
        .id(egui::Id::unique("Workspace"))
        .open(&mut open)
        .default_size(vec2(460.0, 420.0))
        .show(ctx, |ui| {
            let mut dir = choose_folder(app, ui);
            if !cfg!(target_arch = "wasm32")
                && !app.workspace_search.presets
                && let Some(folder) = app.workspace_preview.files.folder_creation.show(ui, &dir)
            {
                app.ui.workspace_dir.clone_from(&folder);
                dir = folder;
                favorites::clear_notice(ui.ctx());
                ui.ctx().request_repaint();
            }
            ui.separator();
            let mut files_changed = false;
            if !cfg!(target_arch = "wasm32") {
                if app.workspace_search.presets {
                    app.workspace_preview.close(app.player.as_ref());
                    show_preset_search(app, ui, &dir);
                    return;
                }
                app.workspace_preview.folder_changed(&dir, app.player.as_ref());
                app.workspace_preview.inspection_panel(ui, app.services.workspace_waveform_cache.as_deref(), app.player.as_ref());
                app.workspace_preview.controls(ui, app.player.as_ref());
                files_changed = app.workspace_preview.files.controls(ui, Path::new(&dir), &app.services);
                search_field(app, ui, &dir, files_changed);
                if app.workspace_search.requested() {
                    let preview = &app.workspace_preview;
                    if let Some((path, open)) =
                        search_results(ui, &app.workspace_search, |path| preview.files.selected(path, preview.selected.as_deref()))
                    {
                        app.workspace_preview.select_file(&path, ui.input(|input| input.modifiers.command) && !open);
                        if open {
                            open_entry(app, &path);
                        }
                    }
                    return;
                }
            }
            let reveal_path = reveal.as_ref().and_then(|target| (target.path.parent() == Some(Path::new(&dir))).then_some(target.path.as_path()));
            let scroll_to_reveal = reveal_path.is_some() && reveal.as_ref().is_some_and(|target| target.scroll);
            let preview = &app.workspace_preview;
            let select = |path: &Path| preview.files.selected(path, preview.selected.as_deref().or(reveal_path));
            match directory::show(ui, &dir, reveal_path, scroll_to_reveal, files_changed, select) {
                Some(directory::Action::Transfer(file, folder)) => app.workspace_preview.files.transfer(ui, file, folder),
                Some(directory::Action::Select(entry, open)) if !entry.is_dir() => {
                    app.workspace_preview.select_file(&entry.path, ui.input(|input| input.modifiers.command) && !open);
                    if open {
                        open_entry(app, &entry.path);
                    }
                }
                Some(directory::Action::Select(entry, true)) => {
                    let folder = soundcraft_engine::file_access::check_read(&entry.path)
                        .and_then(|()| crate::dialogs::unicode(&entry.path).map_err(|error| error.to_string()));
                    match folder {
                        Ok(path) => {
                            app.ui.workspace_dir = path.to_owned();
                            favorites::clear_notice(ctx);
                        }
                        Err(error) => app.ui.status = crate::localization::error_text(&error),
                    }
                }
                _ => {}
            }
            if let Some(path) = reveal_path.filter(|_| scroll_to_reveal) {
                ctx.data_mut(|data| data.insert_temp(reveal_key, WorkspaceReveal { path: path.to_owned(), scroll: false }));
            } else if reveal_path.is_none() {
                ctx.data_mut(|data| data.remove::<WorkspaceReveal>(reveal_key));
            }
            ui.label(egui::RichText::new(text("Double-click a row or focus it and press Enter to open it.")).small());
        });
    if !open {
        app.workspace_search.clear();
        app.workspace_preview.close(app.player.as_ref());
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
        let location = ui.label(egui::RichText::new(&dir).small());
        ui.ctx().accesskit_node_builder(location.id, |node| node.set_live(egui::accesskit::Live::Polite));
    });
    favorites::show_notice(ui);
    dir
}

fn show_preset_search(app: &mut SoundApp, ui: &mut egui::Ui, dir: &str) {
    search_field(app, ui, dir, false);
    let search = &mut app.workspace_search;
    if search.query.trim().is_empty() {
        ui.label(text("Enter a tag to find saved track presets in this folder and its subfolders."));
        return;
    }
    if let Some((path, open)) = search_results(ui, search, |path| search.selected_preset.as_deref() == Some(path)) {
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

fn search_field(app: &mut SoundApp, ui: &mut egui::Ui, root: &str, files_changed: bool) {
    use soundcraft_engine::io::WorkspaceTextMatch;

    let search = &mut app.workspace_search;
    let cache = app.services.workspace_metadata_index.as_deref();
    let index_changed = !search.presets && cache.is_some_and(|cache| search.index.controls(ui, root, cache));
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
    let text_match_changed = !search.presets
        && ui
            .horizontal_wrapped(|ui| {
                ui.label(text("Filename match"));
                let phrase = ui.radio_value(&mut search.text_match, WorkspaceTextMatch::Phrase, text("Phrase")).changed();
                let any = ui.radio_value(&mut search.text_match, WorkspaceTextMatch::Any, text("Any term")).changed();
                let all = ui.radio_value(&mut search.text_match, WorkspaceTextMatch::All, text("All terms")).changed();
                phrase || any || all
            })
            .inner;
    ui.horizontal(|ui| {
        let label = ui.label(text(if search.presets { "Search preset tags" } else { "Search filenames" }));
        let field = ui.add(egui::TextEdit::singleline(&mut search.query).desired_width(210.0)).labelled_by(label.id);
        search.update(root, field.changed() || filter_changed || text_match_changed || index_changed || files_changed, cache, ui.ctx());
        if search.busy() && ui.button(text("Cancel Search")).clicked() {
            search.cancel();
        }
    });
}

fn search_results(ui: &mut egui::Ui, search: &WorkspaceSearch, selected: impl Fn(&Path) -> bool) -> Option<(PathBuf, bool)> {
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
            let row = if search.presets {
                ui.selectable_label(selected(path), relative.to_string_lossy())
            } else {
                ui.push_id(path, |ui| files::file_row(ui, selected(path), relative.to_string_lossy(), path)).inner
            }
            .on_hover_text(path.to_string_lossy());
            let activate = row_opened(ui, &row);
            if row.clicked() || activate {
                open = Some((path.clone(), activate));
            }
        }
    });
    open
}

fn row_opened(ui: &egui::Ui, row: &egui::Response) -> bool {
    row.double_clicked() || (row.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)))
}

fn open_entry(app: &mut SoundApp, path: &Path) {
    match soundcraft_engine::file_access::check_read(path) {
        Ok(()) => crate::dialogs::open_path(app, path),
        Err(error) => app.ui.status = crate::localization::error_text(&error),
    }
}
