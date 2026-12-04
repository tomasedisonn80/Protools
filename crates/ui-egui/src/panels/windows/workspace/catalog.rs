use super::{MediaSelection, playback_shortcut, row_opened, row_selected};
use crate::{
    Services, WorkspaceAssetFavorites, WorkspaceAssetRatings,
    localization::{error_text, text},
};
use serde::Serialize;
use serde_json::{Value, json};
use soundcraft_engine::{
    Engine, file_access,
    io::{WorkspaceCatalog, WorkspaceMatches},
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

mod file_comment;
mod tags;

#[derive(Default)]
pub(super) struct CatalogPane {
    document: Option<(PathBuf, WorkspaceCatalog)>,
    pub(super) showing: bool,
    selected: Option<Item>,
    selected_assets: BTreeSet<u64>,
    folder: Option<u64>,
    new_folder: Option<String>,
    notice: Option<Result<&'static str, String>>,
    comment: Option<(BTreeSet<u64>, String)>,
    file_comment: file_comment::FileComment,
    tags: tags::TagPane,
    relink: Option<(u64, PathBuf)>,
    job: Option<CatalogJob>,
    place: Option<(PathBuf, u64)>,
}

struct CatalogJob {
    result: Receiver<Result<WorkspaceCatalog, String>>,
    success: &'static str,
    open: Option<PathBuf>,
}

pub(super) struct SearchSnapshot<'a> {
    pub(super) matches: &'a WorkspaceMatches,
    pub(super) favorites: Option<&'a WorkspaceAssetFavorites>,
}

#[derive(Serialize)]
struct CatalogSnapshot<'a> {
    name: &'a str,
    files: &'a [PathBuf],
    offline: &'a [PathBuf],
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Item {
    Asset(u64),
    Folder(u64),
}

impl CatalogPane {
    pub(super) fn menu(
        &mut self,
        ui: &mut egui::Ui,
        services: &Services,
        folder: &Path,
        files: &BTreeSet<PathBuf>,
        snapshot: Option<SearchSnapshot<'_>>,
    ) {
        self.finish();
        ui.menu_button(text("Catalog"), |ui| {
            if self.job.is_some() {
                ui.label(text("Updating catalog…"));
                return;
            }
            if let Some(pick) = &services.pick_save
                && ui.button(text("New Catalog…")).clicked()
            {
                if let Some(path) = pick("workspace.catalog_create", &folder.join("Media Catalog.json")) {
                    let name = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_owned();
                    self.load("workspace.catalog_create", path, json!({"name": name}), false);
                }
                ui.close();
            }
            if let Some(snapshot) = snapshot {
                self.save_search_control(ui, services, folder, snapshot);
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
                if self.showing {
                    self.tags.toggle_filter(ui);
                }
                if ui.button(text(if self.showing { "Browse Files" } else { "Show Catalog" })).clicked() {
                    self.showing = !self.showing;
                    self.notice = None;
                    ui.close();
                }
                if !self.showing && ui.add_enabled(!files.is_empty(), egui::Button::new(text("Add Selected Files to Catalog"))).clicked() {
                    match serde_json::to_value(files) {
                        Ok(files) => {
                            self.begin_edit(
                                ui.ctx(),
                                json!({"operation": "add", "files": files, "folder": self.folder}),
                                "Selected files added to catalog.",
                            );
                        }
                        Err(error) => self.notice = Some(Err(error.to_string())),
                    }
                    ui.close();
                }
                self.collect_control(ui, services, folder);
                if ui.button(text("Close Catalog")).clicked() {
                    *self = Self::default();
                    ui.close();
                }
            }
        });
    }

    fn collect_control(&mut self, ui: &mut egui::Ui, services: &Services, folder: &Path) {
        let Some(pick) = &services.pick_folder else { return };
        let Some((catalog, document)) = &self.document else { return };
        if !ui.add_enabled(!document.assets.is_empty(), egui::Button::new(text("Collect Catalog Media…"))).clicked() {
            return;
        }
        if let Some(root) = pick(folder)
            && let Some(name) = catalog.file_stem().and_then(std::ffi::OsStr::to_str)
            && let Some(file) = catalog.file_name()
        {
            let output = root.join(crate::localized_format!("{name} Collection", name = name)).join(file);
            match crate::dialogs::unicode(&output) {
                Ok(target) => self.start_job(
                    ui.ctx(),
                    "workspace.catalog_collect",
                    catalog.clone(),
                    json!({"output": target}),
                    Some(output.clone()),
                    "Catalog media collected.",
                ),
                Err(error) => self.notice = Some(Err(error.to_string())),
            }
        }
        ui.close();
    }

    fn save_search_control(&mut self, ui: &mut egui::Ui, services: &Services, folder: &Path, snapshot: SearchSnapshot<'_>) {
        let Some(pick) = &services.pick_save else { return };
        let filtered = snapshot.favorites.map(|favorites| favorites.filter_matches(snapshot.matches));
        let results = filtered.as_ref().unwrap_or(snapshot.matches);
        let ready = !results.paths.is_empty() || !results.offline.is_empty();
        if !ui.add_enabled(ready, egui::Button::new(text("Save Search as Catalog…"))).clicked() {
            return;
        }
        if let Some(path) = pick("workspace.catalog_create", &folder.join("Search Results.json")) {
            let name = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or_default();
            let snapshot = CatalogSnapshot { name, files: &results.paths, offline: &results.offline };
            match serde_json::to_value(snapshot) {
                Ok(params) => self.start_job(ui.ctx(), "workspace.catalog_create", path.clone(), params, Some(path), "Search saved as catalog."),
                Err(error) => self.notice = Some(Err(error.to_string())),
            }
        }
        ui.close();
    }

    pub(super) fn status(&self, ui: &mut egui::Ui) {
        if self.job.is_some() {
            let response = ui.label(text("Updating catalog…"));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
        if let Some(notice) = &self.notice {
            let response = ui.label(match notice {
                Ok(label) => text(label).into(),
                Err(error) => error_text(error),
            });
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, services: &Services, follow: bool, ratings: &WorkspaceAssetRatings) -> Option<MediaSelection> {
        let name = &self.document.as_ref()?.1.name;
        ui.heading(name);
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            self.folder_controls(ui);
            self.asset_controls(ui, services);
        });
        let query = self.tags.query(ui);
        let filtering = !query.as_ref().is_ok_and(|query| query.is_empty());
        let (_, catalog) = self.document.as_ref()?;
        let folder = self.folder;
        let mut children: Vec<_> = catalog.folders.iter().filter(|entry| !filtering && entry.parent == folder).collect();
        children.sort_by(|a, b| a.name.cmp(&b.name));
        let assets: Vec<_> = catalog
            .assets
            .iter()
            .filter(|entry| {
                (filtering || entry.folder == folder)
                    && query.as_ref().is_ok_and(|query| query.matches(entry))
                    && file_access::check_read(&entry.path).is_ok()
            })
            .collect();
        if !self.selected_assets.is_empty() {
            let visible: BTreeSet<_> = assets.iter().map(|entry| entry.id).collect();
            self.selected_assets.retain(|id| visible.contains(id));
            if matches!(self.selected, Some(Item::Asset(id)) if !self.selected_assets.contains(&id)) {
                self.selected = self.selected_assets.last().copied().map(Item::Asset);
                self.relink = None;
            }
        }
        if children.is_empty() && assets.is_empty() && query.is_ok() {
            ui.label(text(if filtering { "No catalog entries match these tags." } else { "This catalog folder is empty." }));
        }
        let mut result = None;
        let mut opened_folder = None;
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("catalog-entries").show_rows(ui, row_height, children.len() + assets.len(), |ui, rows| {
            for index in rows {
                if let Some(folder) = children.get(index) {
                    let selected = Item::Folder(folder.id);
                    let row = ui
                        .push_id(folder.id, |ui| ui.selectable_label(self.selected == Some(selected), crate::localized_format!("📁 {}", folder.name)))
                        .inner;
                    if row_opened(ui, &row) {
                        opened_folder = Some(folder.id);
                        break;
                    }
                    if row.clicked() {
                        if self.selected != Some(selected) {
                            self.relink = None;
                        }
                        self.selected = Some(selected);
                        self.selected_assets.clear();
                    }
                } else {
                    let asset = assets[index - children.len()];
                    let item = Item::Asset(asset.id);
                    let path = asset.path.as_path();
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let available = path.metadata().is_ok_and(|info| info.is_file());
                    let row = ui
                        .push_id(asset.id, |ui| {
                            let label = if available { name.into_owned() } else { crate::localized_format!("{} · Offline", name) };
                            ui.selectable_label(self.selected_assets.contains(&asset.id), ratings.row_label(label, path))
                        })
                        .inner
                        .on_hover_text(path.to_string_lossy());
                    if playback_shortcut(ui, &row, path, available) {
                        continue;
                    }
                    let keyboard_toggle = row.has_focus()
                        && !ui.ctx().any_popup_open()
                        && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
                    let open = !keyboard_toggle && available && row_opened(ui, &row);
                    if keyboard_toggle || open || row_selected(ui, &row, follow) {
                        let toggle = keyboard_toggle || !open && row.clicked() && ui.input(|input| input.modifiers.command);
                        if !toggle {
                            self.selected_assets.clear();
                        }
                        let selected = if toggle && self.selected_assets.remove(&asset.id) {
                            self.selected_assets.last().copied().map(Item::Asset)
                        } else {
                            self.selected_assets.insert(asset.id);
                            Some(item)
                        };
                        if self.selected != selected {
                            self.relink = None;
                        }
                        self.selected = selected;
                        if !toggle {
                            result = Some(MediaSelection { path: path.to_owned(), open, available });
                        }
                    }
                }
            }
        });
        if let Some(folder) = opened_folder {
            self.navigate(Some(folder));
        }
        result
    }

    fn folder_controls(&mut self, ui: &mut egui::Ui) {
        let Some((_, catalog)) = &self.document else { return };
        let folder = catalog.folders.iter().find(|entry| Some(entry.id) == self.folder);
        let parent = folder.and_then(|entry| entry.parent);
        let at_root = folder.is_none();
        let location = folder.map_or_else(|| text("Catalog Root").into(), |entry| folder_path(catalog, entry.id));
        ui.label(location);
        let add = ui
            .horizontal_wrapped(|ui| {
                if ui.add_enabled(!at_root, egui::Button::new(text("Parent Catalog Folder"))).clicked() {
                    self.navigate(parent);
                }
                let add = ui.button(text("New Catalog Folder…"));
                self.move_menu(ui);
                let selected = match self.selected {
                    Some(Item::Asset(id)) if self.selected_assets.len() == 1 => Some(id),
                    _ => None,
                };
                if ui.add_enabled(selected.is_some(), egui::Button::new(text("Remove Catalog Entry"))).clicked()
                    && let Some(id) = selected
                    && self.edit(json!({"operation": "remove", "asset": id}), "Reference removed from catalog.")
                {
                    self.selected = None;
                    self.selected_assets.clear();
                }
                add
            })
            .inner;
        if add.clicked() {
            self.new_folder = Some(String::new());
        }
        let Some(name) = &mut self.new_folder else { return };
        let (field, create, cancel) = ui
            .horizontal_wrapped(|ui| {
                let label = ui.label(text("Catalog folder name"));
                let field = ui
                    .add(egui::TextEdit::singleline(name).desired_width(130.0).char_limit(255).event_filter(egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                        ..Default::default()
                    }))
                    .labelled_by(label.id);
                let create = ui.add_enabled(!name.trim().is_empty(), egui::Button::new(text("Create Folder"))).clicked();
                (field, create, ui.button(text("Cancel")).clicked())
            })
            .inner;
        if add.clicked() {
            field.request_focus();
        }
        let enter = !add.clicked() && (field.has_focus() || field.lost_focus()) && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let escape = field.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if cancel || escape {
            self.new_folder = None;
            add.request_focus();
        } else if (create || enter) && !name.trim().is_empty() {
            let edit = json!({"operation": "add_folder", "name": name, "parent": self.folder});
            if self.edit(edit, "Catalog folder created.") {
                self.new_folder = None;
                add.request_focus();
            } else {
                field.request_focus();
            }
        }
    }

    pub(super) fn take_placement(&mut self) -> Option<(PathBuf, u64)> {
        self.place.take()
    }

    fn asset_controls(&mut self, ui: &mut egui::Ui, services: &Services) {
        if self.selected_assets.len() > 1 {
            self.comment_control(ui);
            return;
        }
        let Some(Item::Asset(id)) = self.selected else { return };
        let Some(asset) = self.document.as_ref().and_then(|(_, catalog)| catalog.assets.iter().find(|asset| asset.id == id)) else { return };
        if file_access::check_read(&asset.path).is_err() {
            return;
        }
        let offline = !asset.path.metadata().is_ok_and(|info| info.is_file());
        if offline
            && asset.audio.is_some()
            && ui.button(text("Place Offline Audio at Edit Cursor")).clicked()
            && let Some((path, _)) = &self.document
        {
            self.place = Some((path.clone(), id));
        }
        self.file_comment.show(ui, id, &asset.path, !offline);
        let tags = self.tags.edit(ui, id, &asset.tags);
        self.comment_control(ui);
        if let Some(tags) = tags
            && self.edit(json!({"operation": "tags", "asset": id, "tags": tags}), "Catalog tags saved.")
        {
            self.tags.clear_editor();
        }

        if offline
            && let Some(pick) = &services.pick_open
            && ui.button(text("Relink Catalog Entry…")).clicked()
            && let Some(path) = pick("workspace.catalog_relink", craft_audio::DECODE_EXTENSIONS)
        {
            self.relink = Some((id, path));
        }
        let Some((asset, candidate)) = &self.relink else { return };
        let confirm = ui.label(crate::localized_format!("Relink to {}?", candidate.display()));
        ui.ctx().accesskit_node_builder(confirm.id, |node| node.set_live(egui::accesskit::Live::Polite));
        let (accept, cancel) = ui.horizontal(|ui| (ui.button(text("Confirm Relink")).clicked(), ui.button(text("Cancel Relink")).clicked())).inner;
        if cancel {
            self.relink = None;
        } else if accept {
            match crate::dialogs::unicode(candidate) {
                Ok(file) => {
                    let edit = json!({"operation": "relink", "asset": asset, "file": file});
                    self.begin_edit(ui.ctx(), edit, "Catalog entry relinked.");
                    self.relink = None;
                }
                Err(error) => self.notice = Some(Err(error.to_string())),
            }
        }
    }

    fn comment_control(&mut self, ui: &mut egui::Ui) {
        let Some((_, catalog)) = &self.document else { return };
        let entries = || catalog.assets.iter().filter(|entry| self.selected_assets.contains(&entry.id));
        let Some(first) = entries().next() else { return };
        if self.comment.as_ref().is_none_or(|(owners, _)| owners != &self.selected_assets) {
            let shared = entries().all(|entry| entry.comment == first.comment);
            self.comment = Some((self.selected_assets.clone(), if shared { first.comment.clone() } else { String::new() }));
        }
        let Some((assets, comment)) = self.comment.as_mut() else { return };
        let many = assets.len() > 1;
        let save = ui
            .horizontal_wrapped(|ui| {
                let label = ui.label(text(if many { "Catalog Comment for Selection" } else { "Catalog Comment" }));
                ui.add(egui::TextEdit::singleline(comment).desired_width(130.0).char_limit(2_048)).labelled_by(label.id);
                let changed = entries().any(|entry| entry.comment != *comment);
                ui.add_enabled(changed, egui::Button::new(text(if many { "Save Comments for Selection" } else { "Save Comment" }))).clicked()
            })
            .inner;
        if save {
            let edit = if many {
                json!({"operation": "comments", "assets": assets, "comment": comment})
            } else {
                json!({"operation": "comment", "asset": first.id, "comment": comment})
            };
            let notice = if many { "Selected catalog comments saved." } else { "Catalog comment saved." };
            self.edit(edit, notice);
        }
    }

    fn move_menu(&mut self, ui: &mut egui::Ui) {
        let mut destination = None;
        ui.add_enabled_ui(self.selected.is_some() && self.selected_assets.len() <= 1, |ui| {
            ui.menu_button(text("Move Catalog Item"), |ui| {
                if self.folder.is_some() && ui.button(text("Catalog Root")).clicked() {
                    destination = Some(None);
                    ui.close();
                }
                if let Some((_, catalog)) = &self.document {
                    let mut folders: Vec<_> = catalog
                        .folders
                        .iter()
                        .filter(|entry| Some(entry.id) != self.folder)
                        .map(|entry| (folder_path(catalog, entry.id), entry.id))
                        .collect();
                    folders.sort();
                    for (name, id) in folders {
                        if ui.add_enabled(self.selected != Some(Item::Folder(id)), egui::Button::new(name)).clicked() {
                            destination = Some(Some(id));
                            ui.close();
                        }
                    }
                }
            });
        });
        if let Some(destination) = destination {
            let edit = match self.selected {
                Some(Item::Asset(id)) => json!({"operation": "move_asset", "asset": id, "folder": destination}),
                Some(Item::Folder(id)) => json!({"operation": "move_folder", "folder": id, "parent": destination}),
                None => return,
            };
            if self.edit(edit, "Catalog item moved.") {
                self.selected = None;
                self.selected_assets.clear();
            }
        }
    }

    fn navigate(&mut self, folder: Option<u64>) {
        self.folder = folder;
        self.selected = None;
        self.selected_assets.clear();
        self.new_folder = None;
        self.comment = None;
        self.file_comment.clear();
        self.tags.clear_editor();
        self.relink = None;
    }

    fn load(&mut self, command: &str, path: PathBuf, params: Value, showing: bool) {
        match execute(command, &path, params) {
            Ok(catalog) => {
                self.document = Some((path, catalog));
                self.tags = tags::TagPane::default();
                self.showing = showing;
                self.navigate(None);
                self.notice = Some(Ok(if showing { "Catalog opened." } else { "Catalog created." }));
            }
            Err(error) => self.notice = Some(Err(error)),
        }
    }

    fn begin_edit(&mut self, ctx: &egui::Context, edit: Value, success: &'static str) {
        let Some((path, _)) = &self.document else { return };
        self.start_job(ctx, "workspace.catalog_edit", path.clone(), json!({"edit": edit}), None, success);
    }

    fn start_job(&mut self, ctx: &egui::Context, command: &'static str, path: PathBuf, params: Value, open: Option<PathBuf>, success: &'static str) {
        if self.job.is_some() {
            return;
        }
        let ctx = ctx.clone();
        let roots = file_access::current();
        let (send, result) = channel();
        self.notice = None;
        match std::thread::Builder::new().name("workspace-catalog".into()).spawn(move || {
            let run = || execute(command, &path, params);
            let result = match roots.as_ref() {
                Some(roots) => file_access::confine(Some(roots), run),
                None => file_access::unconfined(run),
            };
            let _ = send.send(result);
            ctx.request_repaint();
        }) {
            Ok(_) => self.job = Some(CatalogJob { result, success, open }),
            Err(error) => self.notice = Some(Err(error.to_string())),
        }
    }

    fn finish(&mut self) {
        let Some(job) = &self.job else { return };
        let success = job.success;
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Catalog operation stopped unexpectedly.").into()),
        };
        let open = self.job.take().and_then(|job| job.open);
        match result {
            Ok(updated) => {
                if let Some(path) = open {
                    self.document = Some((path, updated));
                    self.tags = tags::TagPane::default();
                    self.showing = true;
                    self.navigate(None);
                } else if let Some((_, catalog)) = &mut self.document {
                    *catalog = updated;
                }
                self.notice = Some(Ok(success));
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

fn folder_path(catalog: &WorkspaceCatalog, id: u64) -> String {
    let mut ancestors = Vec::new();
    let mut current = Some(id);
    while let Some(folder) = current.and_then(|id| catalog.folders.iter().find(|entry| entry.id == id)) {
        ancestors.push(folder.name.as_str());
        current = folder.parent;
    }
    ancestors.reverse();
    ancestors.join(" / ")
}

fn execute(command: &str, path: &Path, mut params: Value) -> Result<WorkspaceCatalog, String> {
    params["path"] = json!(crate::dialogs::unicode(path).map_err(|error| error.to_string())?);
    let result = Engine::default().execute(command, &params).map_err(|error| error.to_string())?;
    serde_json::from_value(result).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use crate::{Services, SoundApp};
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use serde_json::{Value, json};
    use soundcraft_engine::{
        Engine,
        file_access::{AutomationRoots, confine},
    };
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    fn wait_for(h: &mut Harness<'_, SoundApp>, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while h.query_by_label(label).is_none() {
            h.step();
            assert!(Instant::now() < deadline, "Workspace did not display {label}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn write_audio(path: &Path, sample: f32) -> Vec<u8> {
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![sample; 96]] };
        let pcm = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(path, &pcm).unwrap();
        pcm
    }

    fn use_catalog_action(h: &mut Harness<'_, SoundApp>, action: &str) {
        h.get_by_label("Catalog").click_accesskit();
        wait_for(h, action);
        h.get_by_label(action).click_accesskit();
        h.run_steps(3);
    }

    #[test]
    fn workspace_saves_search_results_as_a_named_catalog_and_reopens_the_original_membership() {
        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Saved-Search").unwrap().canonicalize().unwrap();
        let library = fixture.join("Library");
        let nested = library.join("Day 2");
        let catalogs = fixture.join("Catalogs");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir(&catalogs).unwrap();
        let close = library.join("Slate Close.wav");
        let far = nested.join("Slate Far.wav");
        let old_close = write_audio(&close, 0.125);
        let old_far = write_audio(&far, -0.375);
        write_audio(&library.join("Room.wav"), 0.25);
        let output = catalogs.join("Saved Slates.json");
        let save_path = output.clone();
        let services = Services {
            pick_save: Some(Box::new(move |purpose, suggested| {
                assert_eq!(purpose, "workspace.catalog_create");
                assert_eq!(suggested.file_name().unwrap(), "Search Results.json");
                Some(save_path.clone())
            })),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let project = app.engine.session_arc();
        let scope = AutomationRoots::new(&[&library, &catalogs], &[&catalogs]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h =
                Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
                    |ui, app: &mut SoundApp| {
                        app.logic(&ui.ctx().clone());
                        app.ui(ui);
                    },
                    app,
                );
            h.run_steps(3);
            h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
            h.run_steps(2);
            h.event(egui::Event::Text("Slate".into()));
            let relative = far.strip_prefix(&library).unwrap().to_str().unwrap();
            wait_for(&mut h, relative);
            h.get_by_label("Slate Close.wav");

            use_catalog_action(&mut h, "Save Search as Catalog…");
            wait_for(&mut h, "Search saved as catalog.");
            h.get_by_label("Saved Slates");
            h.get_by_label("Slate Close.wav");
            h.get_by_label("Slate Far.wav");
            let saved = std::fs::read(&output).unwrap();
            let doc: Value = serde_json::from_slice(&saved).unwrap();
            let members: std::collections::BTreeSet<_> =
                doc["assets"].as_array().unwrap().iter().map(|asset| asset["path"].as_str().unwrap()).collect();
            assert_eq!(members, [close.to_str().unwrap(), far.to_str().unwrap()].into());

            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
            drop(h);
            let later = library.join("Slate Later.wav");
            write_audio(&later, 0.5);
            assert!(Engine::default().execute("workspace.catalog_create", &json!({"path": output, "name": "Other", "files": [later]})).is_err());
            let mut reopened = catalog_browser(&library, &output);
            wait_for(&mut reopened, "Saved Slates");
            reopened.get_by_label("Slate Close.wav");
            reopened.get_by_label("Slate Far.wav");
            assert!(reopened.query_by_label("Slate Later.wav").is_none());
            assert!(reopened.query_by_label("Room.wav").is_none());
            assert_eq!(std::fs::read(&output).unwrap(), saved);
            assert_eq!(std::fs::read(&close).unwrap(), old_close);
            assert_eq!(std::fs::read(&far).unwrap(), old_far);
            assert!(reopened.state().engine.session().sources.is_empty());
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }

    fn catalog_browser(library: &Path, catalog: &Path) -> Harness<'static, SoundApp> {
        catalog_browser_with_destination(library, catalog, None)
    }

    fn catalog_browser_with_destination(library: &Path, catalog: &Path, destination: Option<PathBuf>) -> Harness<'static, SoundApp> {
        let path = catalog.to_owned();
        let services = Services {
            pick_open: Some(Box::new(move |purpose, _| {
                assert_eq!(purpose, "workspace.catalog_open");
                Some(path.clone())
            })),
            pick_folder: destination.map(|path| Box::new(move |_: &Path| Some(path.clone())) as _),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        use_catalog_action(&mut h, "Open Catalog…");
        h
    }

    #[test]
    fn workspace_persists_catalog_tags_and_finds_only_assets_matching_inclusions_and_exclusions() {
        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Catalog-Tags").unwrap().canonicalize().unwrap();
        let library = fixture.join("Library");
        std::fs::create_dir(&library).unwrap();
        let paths = ["Take A.wav", "Take B.wav", "Take C.wav"].map(|name| library.join(name));
        let originals = paths.each_ref().map(|path| write_audio(path, 0.125));
        let documents = fixture.join("Catalogs");
        std::fs::create_dir(&documents).unwrap();
        let catalog = documents.join("Tagged Assets.json");
        let scope = AutomationRoots::new(&[&library, &documents], &[&documents]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut engine = Engine::default();
            engine.execute("workspace.catalog_create", &json!({"path": catalog, "name": "Tagged Assets", "files": paths})).unwrap();
            let mut h = catalog_browser(&library, &catalog);
            let tags = ["Hall, Footsteps", "hall, footsteps, Reject", "Hall"];
            for (path, tags) in paths.iter().zip(tags) {
                h.get_by_label(path.file_name().unwrap().to_str().unwrap()).click_accesskit();
                wait_for(&mut h, "Edit Catalog Tags…");
                h.get_by_label("Edit Catalog Tags…").click_accesskit();
                wait_for(&mut h, "Catalog Tags");
                h.get_by_role_and_label(Role::TextInput, "Catalog Tags").focus();
                h.run_steps(2);
                h.event(egui::Event::Text(tags.into()));
                h.run_steps(2);
                h.get_by_label("Save Tags").click_accesskit();
                h.run_steps(3);
                h.get_by_label("Catalog tags saved.");
            }
            let before = h.state().engine.session_arc();
            assert!(before.sources.is_empty());
            drop(h);

            let mut reopened = catalog_browser(&library, &catalog);
            use_catalog_action(&mut reopened, "Filter Catalog by Tags");
            let query = |h: &mut Harness<'_, SoundApp>, field, value: &str| {
                h.get_by_role_and_label(Role::TextInput, field).focus();
                h.run_steps(2);
                h.event(egui::Event::Text(value.into()));
                h.run_steps(3);
            };
            query(&mut reopened, "Include Tags", "hAll, Footsteps");
            reopened.get_by_label("Take A.wav");
            reopened.get_by_label("Take B.wav");
            assert!(reopened.query_by_label("Take C.wav").is_none());
            query(&mut reopened, "Exclude Tags", "reject");
            reopened.get_by_label("Take A.wav");
            assert!(reopened.query_by_label("Take B.wav").is_none());
            assert!(reopened.query_by_label("Take C.wav").is_none());
            assert!(reopened.state().engine.session().sources.is_empty());
            let results = engine
                .execute("workspace.catalog_search_tags", &json!({"path": catalog, "include": "hall, footsteps", "exclude": "reject"}))
                .unwrap();
            let assets = results["assets"].as_array().unwrap();
            assert_eq!(assets.len(), 1);
            assert_eq!(assets[0]["path"], json!(paths[0]));
            for (path, bytes) in paths.iter().zip(&originals) {
                assert_eq!(&std::fs::read(path).unwrap(), bytes);
            }
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn workspace_applies_one_catalog_comment_to_three_selected_assets_and_preserves_other_metadata() {
        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Catalog-Comments").unwrap().canonicalize().unwrap();
        let library = fixture.join("Library");
        let documents = fixture.join("Catalogs");
        std::fs::create_dir(&library).unwrap();
        std::fs::create_dir(&documents).unwrap();
        let names = ["Take A.wav", "Take B.wav", "Take C.wav", "Take D.wav"];
        let paths = names.map(|name| library.join(name));
        let originals =
            paths.each_ref().into_iter().zip([0.125, 0.25, -0.375, 0.5]).map(|(path, sample)| write_audio(path, sample)).collect::<Vec<_>>();
        let catalog = documents.join("Dialogue Review.json");
        let scope = AutomationRoots::new(&[&library, &documents], &[&documents]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut engine = Engine::default();
            let created = engine.execute("workspace.catalog_create", &json!({"path": catalog, "name": "Dialogue Review", "files": paths})).unwrap();
            for (index, entry) in created["assets"].as_array().unwrap().iter().enumerate() {
                for edit in [
                    json!({"operation": "comment", "asset": entry["id"], "comment": format!("Original note {index}")}),
                    json!({"operation": "tags", "asset": entry["id"], "tags": [format!("take {}", index + 1)]}),
                ] {
                    engine.execute("workspace.catalog_edit", &json!({"path": catalog, "edit": edit})).unwrap();
                }
            }
            let read_catalog = || serde_json::from_slice::<Value>(&std::fs::read(&catalog).unwrap()).unwrap();
            let original = read_catalog();
            let mut h = catalog_browser(&library, &catalog);
            h.get_by_label(names[0]).click_accesskit();
            wait_for(&mut h, "Catalog Comment");

            let modifiers = egui::Modifiers::COMMAND;
            for name in &names[1..3] {
                h.get_by_label(name).focus();
                h.run_steps(2);
                h.event(egui::Event::ModifiersChanged(modifiers));
                for pressed in [true, false] {
                    h.event(egui::Event::Key { key: egui::Key::Enter, physical_key: None, repeat: false, pressed, modifiers });
                    h.step();
                }
                h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
                h.run_steps(2);
            }
            for name in &names[..3] {
                assert_eq!(h.get_by_label(name).accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
            }
            let note = "Use for the dialogue edit";
            h.get_by_role_and_label(Role::TextInput, "Catalog Comment for Selection").focus();
            h.run_steps(2);
            h.event(egui::Event::Text(note.into()));
            h.run_steps(2);
            h.get_by_label("Save Comments for Selection").click_accesskit();
            wait_for(&mut h, "Selected catalog comments saved.");
            assert!(h.state().engine.session().sources.is_empty());
            drop(h);

            let mut expected = original.clone();
            for entry in expected["assets"].as_array_mut().unwrap() {
                if paths[..3].iter().any(|path| entry["path"] == json!(path)) {
                    entry["comment"] = json!(note);
                }
            }
            let mut reopened = catalog_browser(&library, &catalog);
            for name in names {
                reopened.get_by_label(name);
            }
            reopened.get_by_label(names[0]).click();
            wait_for(&mut reopened, "Catalog Comment");
            assert_eq!(reopened.get_by_role_and_label(Role::TextInput, "Catalog Comment").value().as_deref(), Some(note));
            assert_eq!(read_catalog(), expected);
            for (path, bytes) in paths.iter().zip(originals) {
                assert_eq!(std::fs::read(path).unwrap(), bytes);
            }
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn workspace_collects_same_named_catalog_assets_and_reopens_the_moved_portable_catalog() {
        let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Catalog-Collection")
            .unwrap()
            .canonicalize()
            .unwrap();
        let library = fixture.join("Library");
        let first = library.join("Morning/Tone.wav");
        let second = library.join("Evening/Tone.wav");
        let documents = fixture.join("Catalogs");
        let destination = fixture.join("Delivery");
        let relocated = fixture.join("Moved Delivery");
        for folder in [first.parent().unwrap(), second.parent().unwrap(), &documents, &destination] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let originals = [write_audio(&first, 0.125), write_audio(&second, -0.375)];
        let catalog = documents.join("Tone Takes.json");
        let output = destination.join("Tone Takes Collection/Tone Takes.json");
        let scope = AutomationRoots::new(&[&library, &documents, &destination], &[&documents, &destination]).unwrap().unwrap();

        confine(Some(&scope), || {
            let mut engine = Engine::default();
            engine.execute("workspace.catalog_create", &json!({"path": catalog, "name": "Tone Takes", "files": [first, second]})).unwrap();
            let existing = std::fs::read(&catalog).unwrap();
            let mut h = catalog_browser_with_destination(&library, &catalog, Some(destination.clone()));
            use_catalog_action(&mut h, "Collect Catalog Media…");
            wait_for(&mut h, "Catalog media collected.");
            h.get_by_label("Tone.wav");
            h.get_by_label("Tone copy.wav");
            assert!(h.state().engine.session().sources.is_empty());
            let original_collection = std::fs::read(&output).unwrap();
            let stored: Value = serde_json::from_slice(&original_collection).unwrap();
            let portable_paths: Vec<_> =
                stored["assets"].as_array().unwrap().iter().map(|entry| PathBuf::from(entry["path"].as_str().unwrap())).collect();
            assert_eq!(portable_paths.len(), 2);
            assert_ne!(portable_paths[0], portable_paths[1]);
            assert!(portable_paths.iter().all(|path| path.starts_with("Media") && path.is_relative()));
            assert!(engine.execute("workspace.catalog_collect", &json!({"path": catalog, "output": output})).is_err());
            assert_eq!(std::fs::read(&output).unwrap(), original_collection);
            assert_eq!(std::fs::read(&catalog).unwrap(), existing);
            assert_eq!(std::fs::read(&first).unwrap(), originals[0]);
            assert_eq!(std::fs::read(&second).unwrap(), originals[1]);
        });

        std::fs::rename(&destination, &relocated).unwrap();
        std::fs::rename(&library, fixture.join("Removed Library")).unwrap();
        let output = relocated.join("Tone Takes Collection/Tone Takes.json");
        let scope = AutomationRoots::new(&[&relocated], &[&relocated]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut reopened = catalog_browser(&relocated, &output);
            wait_for(&mut reopened, "Tone Takes");
            reopened.get_by_label("Tone.wav");
            reopened.get_by_label("Tone copy.wav");
            let opened = Engine::default().execute("workspace.catalog_open", &json!({"path": output})).unwrap();
            for (entry, bytes) in opened["assets"].as_array().unwrap().iter().zip(originals) {
                let copied = PathBuf::from(entry["path"].as_str().unwrap());
                assert!(copied.starts_with(&relocated));
                assert_eq!(std::fs::read(copied).unwrap(), bytes);
            }
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
