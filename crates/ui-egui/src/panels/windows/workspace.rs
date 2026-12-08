use crate::{
    Services, SoundApp, WorkspaceAssetFavorites, WorkspaceAssetRatings,
    localization::{error_text, text},
};
use egui::vec2;
use soundcraft_playback::Player;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod catalog;
mod channel_names;
mod column_views;
pub use column_views::WorkspaceColumnViews;
mod directory;
mod favorites;
mod file_comment;
mod files;
mod folder_creation;
mod indexing;
mod inspection;
mod library;
mod metadata_filters;
mod preview;
mod production;
mod ratings;
mod search;
mod speech;
mod transfer_folders;
use preview::WorkspacePreview;
use search::WorkspaceSearch;

const MAIN: u64 = 1;

struct WorkspaceReveal {
    path: PathBuf,
    scroll: bool,
}

#[derive(Default)]
struct Browser {
    location: String,
    search: WorkspaceSearch,
    preview: WorkspacePreview,
    production: production::ProductionSearch,
    speech: speech::SpeechPanel,
    catalog: catalog::CatalogPane,
    directory: directory::Directory,
    columns: column_views::Editor,
    reveal: Option<WorkspaceReveal>,
    favorite_notice: Option<String>,
    focus_location: bool,
}

impl Browser {
    fn close(&mut self, player: Option<&Player>) {
        self.search.clear();
        self.production.close();
        self.speech.close();
        self.preview.close(player);
        self.directory.close();
    }

    fn navigate(&mut self, path: &Path) -> Result<(), String> {
        soundcraft_engine::file_access::check_read(path)?;
        let path = crate::dialogs::unicode(path).map_err(|error| error.to_string())?;
        path.clone_into(&mut self.location);
        self.favorite_notice = None;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct WorkspaceWindows {
    main: Browser,
    extra: BTreeMap<u64, Browser>,
    next: u64,
    bring_to_front: bool,
}

impl WorkspaceWindows {
    pub(crate) fn set_preset_mode(&mut self, presets: bool) {
        self.main.search.set_preset_mode(presets);
    }

    pub(crate) fn open_extra(&mut self, location: String) -> u64 {
        let id = self.next.max(MAIN + 1);
        self.next = id + 1;
        self.extra.insert(id, Browser { location, focus_location: true, ..Browser::default() });
        id
    }

    pub(crate) fn raise(&mut self) {
        self.bring_to_front = true;
    }

    pub(crate) fn stop_previews(&mut self, player: Option<&Player>) {
        self.main.preview.stop(player);
        for browser in self.extra.values_mut() {
            browser.preview.stop(player);
        }
    }

    pub(crate) fn close_all(&mut self, player: Option<&Player>) {
        self.main.close(player);
        for browser in self.extra.values_mut() {
            browser.close(player);
        }
        self.extra.clear();
    }

    fn start_preview(
        &mut self,
        id: u64,
        player: Option<&Player>,
        start: PreviewStart,
        session: std::sync::Arc<soundcraft_model::Session>,
        stopped_at: soundcraft_time::Samples,
    ) {
        self.stop_previews(player);
        if let Some(player) = player.filter(|player| !player.silent) {
            let browser = if id == MAIN { Some(&mut self.main) } else { self.extra.get_mut(&id) };
            if let Some(browser) = browser {
                browser.preview.play(player, matches!(start, PreviewStart::Automatic), session, stopped_at);
            }
        }
    }
}

struct Host<'a> {
    services: &'a Services,
    player: Option<&'a Player>,
    favorites: &'a mut Vec<String>,
    asset_favorites: &'a mut WorkspaceAssetFavorites,
    asset_ratings: &'a mut WorkspaceAssetRatings,
    library_roots: &'a mut BTreeSet<PathBuf>,
    transfer_only_roots: &'a mut BTreeSet<PathBuf>,
    column_views: &'a mut WorkspaceColumnViews,
    index_priority: &'a crate::media_tasks::IndexPriority,
    status: &'a mut String,
}

enum Open {
    Media(PathBuf),
    Preset(PathBuf),
}

enum PreviewStart {
    Manual,
    Automatic,
}

#[derive(Clone)]
struct PlaybackShortcut {
    alternate: bool,
    path: PathBuf,
    available: bool,
}

pub(super) struct MediaSelection {
    path: PathBuf,
    open: bool,
    available: bool,
}

struct MediaRows<'a, Selected> {
    follow: bool,
    selected: Selected,
    ratings: &'a WorkspaceAssetRatings,
}

#[derive(Default)]
struct FrameAction {
    create: bool,
    preview: Option<PreviewStart>,
    transport: bool,
    open: Option<Open>,
    place: Option<(PathBuf, u64)>,
}

impl FrameAction {
    fn accept_media(&mut self, ui: &egui::Ui, preview: &mut WorkspacePreview, player: Option<&Player>, selection: MediaSelection, multiple: bool) {
        let toggle = multiple && !selection.open && ui.input(|input| input.modifiers.command);
        if preview.choose(&selection, toggle, player) {
            self.preview = Some(PreviewStart::Automatic);
        }
        if selection.open && selection.available {
            self.open = Some(Open::Media(selection.path));
        }
    }

    fn shortcut(&mut self, preview: &mut WorkspacePreview, player: Option<&Player>, shortcut: PlaybackShortcut) {
        if preview.space_controls_preview() != shortcut.alternate {
            self.preview = preview.toggle_audition(&shortcut.path, shortcut.available, player).then_some(PreviewStart::Manual);
        } else {
            self.transport = true;
        }
    }
}

pub(crate) fn reveal_source_folder(app: &mut SoundApp, ctx: &egui::Context, source: soundcraft_model::SourceId) -> Result<(), String> {
    let path = soundcraft_engine::io::audio_source_file(&app.engine, source)?;
    let folder = path.parent().ok_or_else(|| "Audio source has no parent folder".to_string())?;
    let browser = &mut app.workspace_windows.main;
    browser.navigate(folder)?;
    app.ui.workspace_dir.clone_from(&browser.location);
    browser.search.set_preset_mode(false);
    browser.search.clear();
    browser.preview.folder_changed(&browser.location, app.player.as_ref());
    browser.preview.select(&path);
    browser.reveal = Some(WorkspaceReveal { path, scroll: true });
    app.ui.show_workspace = true;
    ctx.request_repaint();
    Ok(())
}

fn window_id(id: u64) -> egui::Id {
    if id == MAIN { egui::Id::unique("Workspace") } else { egui::Id::unique(("Workspace", id)) }
}

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let position = app.position();
    let mut host = Host {
        services: &app.services,
        player: app.player.as_ref(),
        favorites: &mut app.ui.workspace_favorite_folders,
        asset_favorites: &mut app.ui.workspace_asset_favorites,
        asset_ratings: &mut app.ui.workspace_asset_ratings,
        library_roots: &mut app.ui.workspace_library_roots,
        transfer_only_roots: &mut app.ui.workspace_transfer_only_roots,
        column_views: &mut app.ui.workspace_column_views,
        index_priority: app.media_tasks.index_priority(),
        status: &mut app.ui.status,
    };
    let windows = &mut app.workspace_windows;
    let mut actions = Vec::new();
    windows.main.location.clone_from(&app.ui.workspace_dir);
    if app.ui.show_workspace
        && let Some(action) = show_window(ctx, MAIN, &mut app.ui.show_workspace, &mut windows.main, &mut host)
    {
        actions.push((MAIN, action));
    }
    if !app.ui.show_workspace {
        windows.main.close(host.player);
    }
    app.ui.workspace_dir.clone_from(&windows.main.location);
    windows.extra.retain(|id, browser| {
        let mut open = true;
        if let Some(action) = show_window(ctx, *id, &mut open, browser, &mut host) {
            actions.push((*id, action));
        }
        if !open {
            browser.close(host.player);
        }
        open
    });
    if std::mem::take(&mut windows.bring_to_front) {
        for id in std::iter::once(MAIN).filter(|_| app.ui.show_workspace).chain(windows.extra.keys().copied()) {
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, window_id(id)));
        }
    }
    let mut openings = Vec::new();
    let mut placements = Vec::new();
    let mut toggle_transport = false;
    for (id, action) in actions {
        if action.create
            && let Some(browser) = if id == MAIN { Some(&windows.main) } else { windows.extra.get(&id) }
        {
            windows.open_extra(browser.location.clone());
            ctx.request_repaint();
        }
        if let Some(start) = action.preview {
            windows.start_preview(id, app.player.as_ref(), start, app.engine.session_arc(), position);
            ctx.request_repaint();
        }
        toggle_transport |= action.transport;
        openings.extend(action.open);
        placements.extend(action.place);
    }
    if toggle_transport {
        let _ = app.run("transport.toggle", serde_json::json!({}));
    }
    for (path, asset) in placements {
        match crate::dialogs::unicode(&path) {
            Ok(path) => {
                let params = serde_json::json!({"path": path, "asset": asset, "at": app.engine.session().edit.selection.start.max(0)});
                if app.run("workspace.place_catalog_placeholder", params).is_ok() {
                    app.ui.status = text("Offline catalog clip placed.").into();
                }
            }
            Err(error) => app.ui.status = error_text(&error.to_string()),
        }
    }
    for open in openings {
        match open {
            Open::Media(path) => open_entry(app, &path),
            Open::Preset(path) => match crate::dialogs::unicode(&path) {
                Ok(path) => {
                    let _ = app.run("track.import_presets", serde_json::json!({"paths": [path]}));
                }
                Err(error) => app.ui.status = error_text(&error.to_string()),
            },
        }
    }
}

fn show_window(ctx: &egui::Context, id: u64, open: &mut bool, browser: &mut Browser, host: &mut Host<'_>) -> Option<FrameAction> {
    let title = if id == MAIN { text("Workspace").into() } else { crate::localized_format!("Workspace {number}", number = id) };
    let mut window = egui::Window::new(title).id(window_id(id)).open(open).default_size(vec2(460.0, 460.0));
    if id != MAIN {
        let stagger = ((id - 2) % 5) as f32 * 24.0;
        window = window.default_pos(ctx.content_rect().right_top() + vec2(-480.0 - stagger, 44.0 + stagger));
    }
    window
        .show(ctx, |ui| {
            let mut action = show_browser(ui, browser, host);
            if let Some(shortcut) = ctx.data_mut(|data| data.remove_temp::<Option<PlaybackShortcut>>(shortcut_id(ui))).flatten() {
                action.shortcut(&mut browser.preview, host.player, shortcut);
            }
            action
        })
        .and_then(|window| window.inner)
}

fn show_browser(ui: &mut egui::Ui, browser: &mut Browser, host: &mut Host<'_>) -> FrameAction {
    let mut action = FrameAction { create: choose_folder(browser, host, ui), ..FrameAction::default() };
    if !cfg!(target_arch = "wasm32") && !browser.search.presets && browser.speech.show(ui, host.services, Path::new(&browser.location)) {
        browser.preview.stop(host.player);
        return action;
    }
    if !cfg!(target_arch = "wasm32") && !browser.search.presets && browser.production.show(ui, host.services, Path::new(&browser.location)) {
        browser.preview.stop(host.player);
        return action;
    }
    if !cfg!(target_arch = "wasm32") && !browser.search.presets {
        let files = &mut browser.preview.files;
        let catalog = &mut browser.catalog;
        let location = Path::new(&browser.location);
        if catalog.showing {
            catalog.menu(ui, host.services, location, files.paths(), None);
        } else {
            let (form, selected) = files.folder_and_selection();
            if let Some(folder) = form.show(ui, &browser.location, |ui| {
                host.asset_favorites.filter_control(ui, location);
                host.asset_favorites.asset_control(ui, browser.preview.selected.as_deref());
                let snapshot = (!browser.search.busy() && browser.search.requested() && browser.search.root == browser.location)
                    .then(|| browser.search.result.as_ref().and_then(|result| result.as_ref().ok()))
                    .flatten()
                    .map(|matches| catalog::SearchSnapshot { matches, favorites: host.asset_favorites.filter_for(location) });
                catalog.menu(ui, host.services, location, selected, snapshot);
            }) {
                browser.location = folder;
                browser.favorite_notice = None;
                ui.ctx().request_repaint();
            }
        }
        catalog.status(ui);
        if catalog.showing {
            browser.preview.folder_changed("media-catalog", host.player);
            let audition = browser.preview.inspection_panel(ui, host.services.workspace_waveform_cache.as_deref(), host.player);
            action.preview = (browser.preview.controls(ui, host.player, host.asset_ratings) || audition).then_some(PreviewStart::Manual);
            if let Some(selection) = catalog.show(ui, host.services, browser.preview.follows_selection(), host.asset_ratings) {
                action.accept_media(ui, &mut browser.preview, host.player, selection, false);
            }
            action.place = catalog.take_placement();
            return action;
        }
    }
    ui.separator();
    let mut files_changed = false;
    if !cfg!(target_arch = "wasm32") {
        if browser.search.presets {
            browser.preview.close(host.player);
            action.open = show_preset_search(browser, host, ui);
            return action;
        }
        browser.preview.folder_changed(&browser.location, host.player);
        let audition = browser.preview.inspection_panel(ui, host.services.workspace_waveform_cache.as_deref(), host.player);
        action.preview = (browser.preview.controls(ui, host.player, host.asset_ratings) || audition).then_some(PreviewStart::Manual);
        files_changed = browser.preview.files.controls(ui, Path::new(&browser.location), host.services);
        search_field(&mut browser.search, host, ui, &browser.location, files_changed);
        if browser.search.requested() {
            let preview = &mut browser.preview;
            let favorites = host.asset_favorites.filter_for(Path::new(&browser.location));
            let rows = MediaRows {
                follow: preview.follows_selection(),
                selected: |path: &Path| preview.files.selected(path, preview.selected.as_deref()),
                ratings: host.asset_ratings,
            };
            if let Some(selection) = search_results(ui, &browser.search, favorites, rows) {
                action.accept_media(ui, preview, host.player, selection, true);
            }
            return action;
        }
    }
    show_directory(browser, host, ui, files_changed, &mut action);
    action
}

fn show_directory(browser: &mut Browser, host: &mut Host<'_>, ui: &mut egui::Ui, changed: bool, action: &mut FrameAction) {
    if browser.reveal.as_ref().is_some_and(|target| target.path.parent() != Some(Path::new(&browser.location))) {
        browser.reveal = None;
    }
    let reveal = browser.reveal.as_mut().map(|target| (target.path.as_path(), std::mem::take(&mut target.scroll)));
    let revealed_path = reveal.map(|(path, _)| path);
    let preview = &mut browser.preview;
    let selected = |path: &Path| preview.files.selected(path, preview.selected.as_deref().or(revealed_path));
    let favorites = host.asset_favorites.filter_for(Path::new(&browser.location));
    let rows = MediaRows { follow: preview.follows_selection(), selected, ratings: host.asset_ratings };
    if !cfg!(target_arch = "wasm32") {
        browser.columns.show(ui, host.column_views);
    }
    let view = directory::View { selection: rows, layout: browser.columns.layout };
    let choice = browser.directory.show(ui, &browser.location, reveal, changed, favorites, view);
    ui.label(egui::RichText::new(text("Double-click a row or focus it and press Enter to open it.")).small());
    match choice {
        Some(directory::Action::Transfer(file, folder)) => preview.files.transfer(ui, file, folder),
        Some(directory::Action::Select(entry, open)) if !entry.is_dir() => {
            let selection = MediaSelection { path: entry.path, open, available: true };
            action.accept_media(ui, preview, host.player, selection, true);
        }
        Some(directory::Action::Select(entry, true)) => {
            if let Err(error) = browser.navigate(&entry.path) {
                *host.status = error_text(&error);
            }
        }
        _ => {}
    }
}

fn choose_folder(browser: &mut Browser, host: &mut Host<'_>, ui: &mut egui::Ui) -> bool {
    if browser.location.is_empty() {
        browser.location = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    }
    let create = ui
        .horizontal_wrapped(|ui| {
            let dir = Path::new(&browser.location);
            let focus_location = std::mem::take(&mut browser.focus_location);
            let parent = ui.button("⬆").accessible_name(text("Parent folder")).on_hover_text(text("Parent folder"));
            let picked = host.services.pick_folder.as_ref().and_then(|pick| {
                let chooser = ui.button(text("Choose Folder…"));
                if focus_location {
                    chooser.request_focus();
                }
                chooser.clicked().then(|| pick(dir)).flatten()
            });
            if focus_location && host.services.pick_folder.is_none() {
                parent.request_focus();
            }
            let chosen = if parent.clicked() { dir.parent().filter(|path| !path.as_os_str().is_empty()).map(Path::to_owned) } else { picked };
            if let Some(path) = chosen
                && let Err(error) = browser.navigate(&path)
            {
                *host.status = error_text(&error);
            }
            if let Some(chosen) = favorites::menu(ui, host.favorites, &browser.location, &mut browser.favorite_notice) {
                browser.location = chosen;
            }
            let create = !cfg!(target_arch = "wasm32") && ui.button(text("New Workspace Window")).clicked();
            if !cfg!(target_arch = "wasm32") && !browser.search.presets {
                library::menu(ui, host, Path::new(&browser.location), &mut browser.search);
                transfer_folders::menu(ui, host, Path::new(&browser.location));
            }
            create
        })
        .inner;
    let location = ui.label(egui::RichText::new(&browser.location).small());
    ui.ctx().accesskit_node_builder(location.id, |node| node.set_live(egui::accesskit::Live::Polite));
    if let Some(notice) = &browser.favorite_notice {
        let notice = ui.label(notice);
        ui.ctx().accesskit_node_builder(notice.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
    create
}

fn show_preset_search(browser: &mut Browser, host: &Host<'_>, ui: &mut egui::Ui) -> Option<Open> {
    let search = &mut browser.search;
    search_field(search, host, ui, &browser.location, false);
    if search.query.trim().is_empty() {
        ui.label(text("Enter a tag to find saved track presets in this folder and its subfolders."));
        return None;
    }
    let rows = MediaRows { follow: false, selected: |path: &Path| search.selected_preset.as_deref() == Some(path), ratings: host.asset_ratings };
    let MediaSelection { path, open, .. } = search_results(ui, search, None, rows)?;
    search.selected_preset = Some(path.clone());
    open.then_some(Open::Preset(path))
}

fn search_field(search: &mut WorkspaceSearch, host: &Host<'_>, ui: &mut egui::Ui, root: &str, files_changed: bool) {
    use soundcraft_engine::io::WorkspaceTextMatch;

    let cache = host.services.workspace_metadata_index.as_deref();
    let index_changed =
        !search.presets && cache.is_some_and(|cache| search.index.controls(ui, root, cache, &mut search.catalog, host.index_priority));
    if index_changed && search.catalog {
        search.library = false;
    }
    let library_changed = search.set_library_roots(host.library_roots);
    let filter_changed = !search.presets
        && ui
            .horizontal(|ui| {
                let stereo = ui.checkbox(&mut search.stereo_only, text("Stereo only")).changed();
                let label = ui.label(text("Sample rate (Hz)"));
                let rate =
                    ui.add(egui::TextEdit::singleline(&mut search.sample_rate).hint_text(text("Any")).desired_width(80.0)).labelled_by(label.id);
                search.metadata.toggle(ui);
                stereo || rate.changed()
            })
            .inner;
    let metadata_changed = !search.presets && search.metadata.controls(ui);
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
        let label = ui.label(text(if search.presets {
            "Search preset tags"
        } else if search.library {
            "Search library filenames"
        } else {
            "Search filenames"
        }));
        let field = ui.add(egui::TextEdit::singleline(&mut search.query).desired_width(210.0)).labelled_by(label.id);
        search.update(
            root,
            field.changed() || filter_changed || text_match_changed || metadata_changed || index_changed || library_changed || files_changed,
            cache,
            ui.ctx(),
        );
        if search.busy() && ui.button(text("Cancel Search")).clicked() {
            search.cancel();
        }
    });
}

fn search_results(
    ui: &mut egui::Ui,
    search: &WorkspaceSearch,
    favorites: Option<&WorkspaceAssetFavorites>,
    presentation: MediaRows<'_, impl Fn(&Path) -> bool>,
) -> Option<MediaSelection> {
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
    let filtered = favorites.map(|favorites| favorites.filter_matches(report));
    let report = filtered.as_ref().unwrap_or(report);
    if report.paths.is_empty() && report.offline.is_empty() {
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
    if search.catalog {
        let status =
            ui.label(crate::localized_format!("{online} online · {offline} offline", online = report.paths.len(), offline = report.offline.len()));
        ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
    let root = (!search.catalog && !search.library).then(|| std::path::absolute(&search.root).ok()).flatten();
    let mut selection = None;
    let follow = presentation.follow;
    let row_height = ui.spacing().interact_size.y;
    let confirmed = report.paths.len();
    let online = confirmed + report.metadata_unavailable.len();
    let count = online + report.offline.len();
    let focus_id = ui.scope_id().with("search-result-focus");
    let pending_focus = ui.ctx().data_mut(|data| data.remove_temp::<(usize, PathBuf)>(focus_id));
    let mut scroll = egui::ScrollArea::vertical().id_salt("workspace-search-results");
    if let Some((index, _)) = &pending_focus {
        scroll = scroll.vertical_scroll_offset(*index as f32 * (row_height + ui.spacing().item_spacing.y));
    }
    scroll.show_rows(ui, row_height, count, |ui, rows| {
        let mut next = None;
        let mut shown = Vec::new();
        for index in rows {
            let Some((path, available, row)) = show_search_row(ui, report, root.as_deref(), search.presets, index, &presentation) else {
                continue;
            };
            if !search.presets && playback_shortcut(ui, &row, path, available) {
                continue;
            }
            let activate = available && row_opened(ui, &row);
            if activate || row_selected(ui, &row, follow) {
                selection = Some(MediaSelection { path: path.clone(), open: activate, available });
            }
            let step = preview_row_step(ui, &row, follow);
            if follow {
                if pending_focus.as_ref().is_some_and(|(wanted, file)| *wanted == index && file == path) {
                    focus_preview_row(ui, &row);
                }
                if let Some(step) = step {
                    next = adjacent_result(report, index, step);
                }
                shown.push((index, row));
            }
        }
        if let Some((index, target)) = next {
            if let Some((_, row)) = shown.iter().find(|(shown, _)| *shown == index) {
                focus_preview_row(ui, row);
            } else {
                ui.ctx().data_mut(|data| data.insert_temp(focus_id, (index, target.path.clone())));
                ui.ctx().request_repaint();
            }
            selection = Some(target);
        }
    });
    selection
}

fn show_search_row<'a>(
    ui: &mut egui::Ui,
    report: &'a soundcraft_engine::io::WorkspaceMatches,
    root: Option<&Path>,
    presets: bool,
    index: usize,
    presentation: &MediaRows<'_, impl Fn(&Path) -> bool>,
) -> Option<(&'a PathBuf, bool, egui::Response)> {
    let confirmed = report.paths.len();
    let online = confirmed + report.metadata_unavailable.len();
    let available = index < online;
    let path = if index < confirmed {
        &report.paths[index]
    } else if available {
        &report.metadata_unavailable[index - confirmed]
    } else {
        &report.offline[index - online]
    };
    let relative = root.and_then(|root| path.strip_prefix(root).ok()).unwrap_or(path);
    if available && index >= confirmed {
        ui.label(crate::localized_format!("{} · Metadata unavailable", relative.display())).on_hover_text(path.to_string_lossy());
        return None;
    }
    let selected = (presentation.selected)(path);
    let row = if !available {
        let label = crate::localized_format!("{} · Offline", path.display());
        let label = presentation.ratings.row_label(label, path);
        if !presentation.follow {
            ui.label(label).on_hover_text(path.to_string_lossy());
            return None;
        }
        ui.push_id(path, |ui| ui.selectable_label(selected, label)).inner
    } else if presets {
        ui.selectable_label(selected, relative.to_string_lossy())
    } else {
        let label = presentation.ratings.row_label(relative.to_string_lossy(), path);
        ui.push_id(path, |ui| files::file_row(ui, selected, label, path)).inner
    }
    .on_hover_text(path.to_string_lossy());
    Some((path, available, row))
}

fn adjacent_result(report: &soundcraft_engine::io::WorkspaceMatches, index: usize, step: isize) -> Option<(usize, MediaSelection)> {
    let online = report.paths.len();
    let hidden = report.metadata_unavailable.len();
    let current = if index < online { index } else { index - hidden };
    let next = current.checked_add_signed(step)?;
    let (displayed, path, available) =
        if next < online { (next, report.paths.get(next)?, true) } else { (next + hidden, report.offline.get(next - online)?, false) };
    Some((displayed, MediaSelection { path: path.clone(), open: false, available }))
}

fn preview_row_step(ui: &egui::Ui, row: &egui::Response, follow: bool) -> Option<isize> {
    if !row.has_focus() {
        return None;
    }
    ui.memory_mut(|memory| memory.set_focus_lock_filter(row.id, egui::EventFilter { vertical_arrows: follow, ..Default::default() }));
    if !follow {
        return None;
    }
    ui.input_mut(|input| {
        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
            Some(-1)
        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
            Some(1)
        } else {
            None
        }
    })
}

fn focus_preview_row(ui: &egui::Ui, row: &egui::Response) {
    ui.memory_mut(|memory| memory.request_focus_with_filter(row.id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
    row.scroll_to_me(None);
}

fn row_selected(ui: &egui::Ui, row: &egui::Response, follow: bool) -> bool {
    row.clicked() || follow && row.gained_focus() && ui.input(|input| !input.pointer.any_down() && !input.modifiers.command)
}

fn shortcut_id(ui: &egui::Ui) -> egui::Id {
    ui.layer_id().id.with("workspace-playback-shortcut")
}

fn playback_shortcut(ui: &egui::Ui, row: &egui::Response, path: &Path, available: bool) -> bool {
    if !row.has_focus() || ui.ctx().any_popup_open() {
        return false;
    }
    let alternate = ui.input_mut(|input| {
        if input.consume_key(egui::Modifiers::SHIFT, egui::Key::Space) {
            Some(true)
        } else {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Space).then_some(false)
        }
    });
    let Some(alternate) = alternate else { return false };
    let shortcut = PlaybackShortcut { alternate, path: path.to_owned(), available };
    ui.ctx().data_mut(|data| data.insert_temp(shortcut_id(ui), Some(shortcut)));
    true
}

fn row_opened(ui: &egui::Ui, row: &egui::Response) -> bool {
    row.double_clicked() || (row.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)))
}

fn open_entry(app: &mut SoundApp, path: &Path) {
    match soundcraft_engine::file_access::check_read(path) {
        Ok(()) => crate::dialogs::open_path(app, path),
        Err(error) => app.ui.status = error_text(&error),
    }
}
