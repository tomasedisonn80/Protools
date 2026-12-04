use super::{
    MediaRows,
    column_views::{Column, Layout},
    files::{FileDrag, drop_file, file_row},
};
use crate::{
    WorkspaceAssetFavorites,
    localization::{error_text, text},
};
use soundcraft_engine::file_access::{self, AutomationRoots};
use soundcraft_engine::io::is_workspace_media;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};
use std::time::SystemTime;

mod order;

use order::{AudioColumns, Key, Order};

const PAGE_SIZE: usize = 256;

// Folders stay first. Case-insensitive names and paths break ties in either sort direction.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Entry {
    file: bool,
    keys: [Key; 2],
    sort_name: String,
    pub(super) path: PathBuf,
    audio: Option<AudioColumns>,
}

impl Entry {
    fn new(path: PathBuf, is_dir: bool, order: Order, read_metadata: bool) -> Self {
        let sort_name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let (keys, audio) = order.entry(&path, is_dir, &sort_name, read_metadata);
        Self { file: !is_dir, keys, sort_name, path, audio }
    }

    pub(super) fn is_dir(&self) -> bool {
        !self.file
    }
}

enum Anchor {
    First,
    At(PathBuf),
    After(Entry),
    Before(Entry),
}

#[derive(Default)]
struct Page {
    entries: Vec<Entry>,
    offset: usize,
    total: usize,
}

impl Page {
    fn read(site: &Site, anchor: &Anchor, favorites: Option<&WorkspaceAssetFavorites>, cancelled: &AtomicBool) -> Result<Self, String> {
        file_access::check_read(&site.dir)?;
        let sort_metadata = site.order.needs_audio();
        let precise_anchor = match anchor {
            Anchor::At(path) => Some(Entry::new(path.clone(), false, site.order, sort_metadata)),
            Anchor::After(entry) | Anchor::Before(entry) => {
                let mut anchor = entry.clone();
                if !sort_metadata {
                    anchor.audio = None;
                }
                Some(anchor)
            }
            Anchor::First => None,
        };
        let mut page = Self::default();
        let mut entries = BTreeSet::new();
        let mut before = 0;
        for entry in std::fs::read_dir(&site.dir).map_err(|error| error.to_string())?.flatten() {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(Self::default());
            }
            let path = entry.path();
            let revealed = site.reveal.as_deref() == Some(path.as_path());
            let is_dir = !revealed && entry.file_type().is_ok_and(|kind| kind.is_dir());
            if !revealed && (entry.file_name().to_string_lossy().starts_with('.') || !is_dir && !is_workspace_media(&path)) {
                continue;
            }
            if favorites.is_some_and(|favorites| !revealed && (is_dir || !favorites.contains(&path))) || file_access::check_read(&path).is_err() {
                continue;
            }

            page.total += 1;
            let entry = Entry::new(path, is_dir, site.order, sort_metadata);
            let earlier = precise_anchor.as_ref().is_some_and(|key| if matches!(anchor, Anchor::After(_)) { entry <= *key } else { entry < *key });
            before += usize::from(earlier);
            if earlier == matches!(anchor, Anchor::Before(_)) {
                entries.insert(entry);
                if entries.len() > PAGE_SIZE {
                    if earlier {
                        entries.pop_first();
                    } else {
                        entries.pop_last();
                    }
                }
            }
        }
        page.offset = if matches!(anchor, Anchor::Before(_)) { before - entries.len() } else { before };
        page.entries = entries.into_iter().collect();
        if site.read_metadata && !sort_metadata {
            for entry in page.entries.iter_mut().filter(|entry| entry.file) {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Self::default());
                }
                entry.audio = AudioColumns::read(&entry.path);
            }
        }
        Ok(page)
    }
}

struct Location<'a> {
    dir: &'a str,
    reveal: Option<&'a Path>,
    favorite_revision: Option<u64>,
    roots: Option<Arc<AutomationRoots>>,
    modified: Option<SystemTime>,
    order: Order,
    read_metadata: bool,
}

impl<'a> Location<'a> {
    fn new(dir: &'a str, reveal: Option<&'a Path>, favorites: Option<&WorkspaceAssetFavorites>, order: Order, read_metadata: bool) -> Self {
        let modified = file_access::check_read(dir).ok().and_then(|()| std::fs::metadata(dir).ok()).and_then(|info| info.modified().ok());
        Self {
            dir,
            reveal,
            favorite_revision: favorites.map(WorkspaceAssetFavorites::revision),
            roots: file_access::current(),
            modified,
            order,
            read_metadata,
        }
    }

    fn owned(&self) -> Site {
        Site {
            dir: self.dir.into(),
            reveal: self.reveal.map(Path::to_owned),
            favorite_revision: self.favorite_revision,
            roots: self.roots.clone(),
            modified: self.modified,
            order: self.order,
            read_metadata: self.read_metadata,
        }
    }
}

#[derive(Clone)]
struct Site {
    dir: String,
    reveal: Option<PathBuf>,
    favorite_revision: Option<u64>,
    roots: Option<Arc<AutomationRoots>>,
    modified: Option<SystemTime>,
    order: Order,
    read_metadata: bool,
}

impl Site {
    fn matches(&self, location: &Location<'_>) -> bool {
        let same_roots = match (&self.roots, &location.roots) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        same_roots
            && self.favorite_revision == location.favorite_revision
            && self.dir == location.dir
            && self.reveal.as_deref() == location.reveal
            && self.modified == location.modified
            && self.order == location.order
            && self.read_metadata == location.read_metadata
    }

    fn read(&self, anchor: &Anchor, favorites: Option<&WorkspaceAssetFavorites>, cancelled: &AtomicBool) -> Result<Page, String> {
        let page = Page::read(self, anchor, favorites, cancelled)?;
        // Recover from a folder changing between painting the navigation and opening the next page.
        if page.entries.is_empty() && page.total > 0 {
            return Page::read(self, &Anchor::First, favorites, cancelled);
        }
        Ok(page)
    }
}

struct Pending {
    site: Site,
    result: Receiver<Result<Page, String>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Directory {
    order: Order,
    order_open: bool,
    page: Option<(Site, Result<Page, String>)>,
    pending: Option<Pending>,
    reset_scroll: bool,
}

impl Directory {
    pub(super) fn close(&mut self) {
        self.page = None;
        self.pending = None;
    }

    fn poll(&mut self, location: &Location<'_>) {
        let Some(pending) = &self.pending else { return };
        if !pending.site.matches(location) {
            pending.cancelled.store(true, Ordering::Relaxed);
        }
        let page = match pending.result.try_recv() {
            Ok(page) => page,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Reading file metadata stopped unexpectedly.").into()),
        };
        if !pending.cancelled.load(Ordering::Relaxed) {
            self.page = Some((pending.site.clone(), page));
            self.reset_scroll = true;
        }
        self.pending = None;
    }

    fn load(&mut self, ui: &egui::Ui, location: &Location<'_>, anchor: Anchor, favorites: Option<&WorkspaceAssetFavorites>) {
        let site = location.owned();
        self.page = None;
        if !site.read_metadata {
            let page = site.read(&anchor, favorites, &AtomicBool::new(false));
            self.page = Some((site, page));
            self.reset_scroll = true;
            return;
        }
        if self.pending.is_some() {
            return;
        }
        let input = site.clone();
        let favorites = favorites.cloned();
        let cancelled = Arc::new(AtomicBool::new(false));
        let active = Arc::clone(&cancelled);
        let ctx = ui.ctx().clone();
        let (send, result) = channel();
        let worker = std::thread::Builder::new().name("workspace-sort".into()).spawn(move || {
            let page = crate::import::with_launch_access(input.roots.as_ref(), || input.read(&anchor, favorites.as_ref(), &active));
            let _ = send.send(page);
            ctx.request_repaint();
        });
        match worker {
            Ok(_) => self.pending = Some(Pending { site, result, cancelled }),
            Err(error) => self.page = Some((site, Err(error.to_string()))),
        }
    }
}

pub(super) enum Action {
    Select(Entry, bool),
    Transfer(FileDrag, PathBuf),
}

pub(super) struct View<'a, Select> {
    pub(super) selection: MediaRows<'a, Select>,
    pub(super) layout: Option<Layout>,
}

impl Directory {
    /// Only the current page is retained. Sorting by audio properties reads the headers on a worker.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        dir: &str,
        reveal: Option<(&Path, bool)>,
        reload: bool,
        favorites: Option<&WorkspaceAssetFavorites>,
        view: View<'_, impl Fn(&Path) -> bool>,
    ) -> Option<Action> {
        let View { selection, layout } = view;
        let (reveal, scroll_to_reveal) = reveal.map_or((None, false), |(path, scroll)| (Some(path), scroll));
        if self.order_open {
            self.order.controls(ui);
        }
        let read_metadata = self.order.needs_audio() || layout.is_some_and(Layout::needs_audio);
        let location = Location::new(dir, reveal, favorites, self.order, read_metadata);
        self.poll(&location);
        if (scroll_to_reveal || reload)
            && let Some(pending) = &self.pending
        {
            pending.cancelled.store(true, Ordering::Relaxed);
        }
        let current = self.page.as_ref().is_some_and(|(site, _)| site.matches(&location));
        if !current || scroll_to_reveal || reload {
            let anchor = reveal.map_or(Anchor::First, |path| Anchor::At(path.to_owned()));
            self.load(ui, &location, anchor, favorites);
        }
        let ready = self.page.as_ref().and_then(|(_, page)| page.as_ref().ok());
        if let Some(anchor) = navigation(ui, ready, &mut self.order_open) {
            self.load(ui, &location, anchor, favorites);
            ui.ctx().request_repaint();
        }
        let (_, page) = match &self.page {
            Some(page) => page,
            None => {
                let label = ui.label(text("Reading file metadata…"));
                ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
                return None;
            }
        };
        match page {
            Ok(page) => show_rows(ui, page, reveal, std::mem::take(&mut self.reset_scroll), self.order.needs_audio(), selection, layout),
            Err(error) => {
                ui.label(error_text(error));
                None
            }
        }
    }
}

fn navigation(ui: &mut egui::Ui, page: Option<&Page>, order_open: &mut bool) -> Option<Anchor> {
    ui.horizontal_wrapped(|ui| {
        let previous = ui.add_enabled(page.is_some_and(|page| page.offset > 0), egui::Button::new(text("Previous Page")));
        let next = ui.add_enabled(page.is_some_and(|page| page.offset + page.entries.len() < page.total), egui::Button::new(text("Next Page")));
        if !cfg!(target_arch = "wasm32") {
            ui.toggle_value(order_open, text("Sort Files"));
        }
        let page = page?;
        if previous.clicked() {
            page.entries.first().cloned().map(Anchor::Before)
        } else if next.clicked() {
            page.entries.last().cloned().map(Anchor::After)
        } else {
            None
        }
    })
    .inner
}

fn show_rows(
    ui: &mut egui::Ui,
    page: &Page,
    reveal: Option<&Path>,
    reset_scroll: bool,
    show_audio: bool,
    selection: MediaRows<'_, impl Fn(&Path) -> bool>,
    layout: Option<Layout>,
) -> Option<Action> {
    let MediaRows { follow, selected, ratings } = selection;
    let count = if page.total == 0 {
        text("No supported files or folders.").to_owned()
    } else {
        crate::localized_format!(
            "Showing {first}–{last} of {total} items",
            first = page.offset + 1,
            last = page.offset + page.entries.len(),
            total = page.total
        )
    };
    let count = ui.label(count);
    ui.ctx().accesskit_node_builder(count.id, |node| node.set_live(egui::accesskit::Live::Polite));

    let mut scroll = if layout.is_some() { egui::ScrollArea::both() } else { egui::ScrollArea::vertical() };
    scroll = scroll.id_salt("workspace-directory-rows");
    if reset_scroll {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    let mut action = None;
    scroll.show(ui, |ui| {
        if let Some(layout) = layout {
            layout.row::<()>(ui, |ui, column| {
                let name = column.label();
                let label = ui.strong(name);
                ui.ctx().accesskit_node_builder(label.id, |node| {
                    node.set_role(egui::Role::ColumnHeader);
                    node.set_label(name);
                });
                None
            });
        }
        let mut shown = Vec::new();
        let mut next = None;
        for (index, entry) in page.entries.iter().enumerate() {
            let path = entry.path.as_path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let icon = if entry.is_dir() {
                "📁"
            } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("aaf")) {
                "📄"
            } else {
                "🔊"
            };
            let Some(row) = ui
                .push_id(path, |ui| {
                    let label = format!("{icon} {name}");
                    let name_cell = |ui: &mut egui::Ui| {
                        if entry.is_dir() {
                            ui.selectable_label(selected(path), &label)
                        } else {
                            file_row(ui, selected(path), ratings.row_label(label.clone(), path), path)
                        }
                    };
                    if let Some(layout) = layout {
                        layout.row(ui, |ui, column| {
                            if column == Column::Name {
                                Some(name_cell(ui))
                            } else {
                                if !entry.is_dir() {
                                    ui.label(AudioColumns::value_for(entry.audio.as_ref(), column));
                                }
                                None
                            }
                        })
                    } else if !entry.is_dir() && show_audio {
                        Some(
                            ui.horizontal(|ui| {
                                let row = name_cell(ui);
                                AudioColumns::show(entry.audio.as_ref(), ui);
                                row
                            })
                            .inner,
                        )
                    } else {
                        Some(name_cell(ui))
                    }
                })
                .inner
            else {
                continue;
            };
            if entry.is_dir()
                && let Some(file) = drop_file(ui, &row)
            {
                action = Some(Action::Transfer(file, path.to_owned()));
                break;
            }
            if reset_scroll && reveal == Some(path) {
                row.scroll_to_me(Some(egui::Align::Center));
            } else if row.gained_focus() {
                row.scroll_to_me(None);
            }
            if !entry.is_dir() && super::playback_shortcut(ui, &row, path, true) {
                continue;
            }
            let open = super::row_opened(ui, &row);
            if open || super::row_selected(ui, &row, follow && !entry.is_dir()) {
                action = Some(Action::Select(entry.clone(), open));
            }
            let step = super::preview_row_step(ui, &row, follow);
            if follow {
                if let Some(step) = step {
                    next = index.checked_add_signed(step);
                }
                shown.push(row);
            }
        }
        if let Some(index) = next
            && let Some(row) = shown.get(index)
        {
            super::focus_preview_row(ui, row);
            if let Some(entry) = page.entries.get(index).filter(|entry| !entry.is_dir()) {
                action = Some(Action::Select(entry.clone(), false));
            }
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::{Anchor, Order, PAGE_SIZE, Page, Site};
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn visible_metadata_keeps_directory_pagination_anchors_exact() {
        let folder =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Column-Pages").unwrap().canonicalize().unwrap();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 96]] };
        let pcm = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        let path = |index| folder.join(format!("Take {index:03}.wav"));
        for index in 0..=PAGE_SIZE {
            std::fs::write(path(index), &pcm).unwrap();
        }
        let scope = AutomationRoots::new(&[&folder], &[]).unwrap().unwrap();
        confine(Some(&scope), || {
            let site = Site {
                dir: folder.to_str().unwrap().to_owned(),
                reveal: None,
                favorite_revision: None,
                roots: Some(scope.clone()),
                modified: None,
                order: Order::default(),
                read_metadata: true,
            };
            let cancelled = AtomicBool::new(false);
            let first = Page::read(&site, &Anchor::First, None, &cancelled).unwrap();
            let last = first.entries.last().unwrap();
            assert_eq!(last.path, path(PAGE_SIZE - 1));
            assert!(last.audio.is_some());
            let next = Page::read(&site, &Anchor::After(last.clone()), None, &cancelled).unwrap();
            assert_eq!(next.offset, PAGE_SIZE);
            let only = &next.entries[0];
            assert_eq!(next.entries.len(), 1);
            assert_eq!(only.path, path(PAGE_SIZE));
            assert!(only.audio.is_some());
            let previous = Page::read(&site, &Anchor::Before(only.clone()), None, &cancelled).unwrap();
            assert_eq!(previous.offset, 0);
            assert!(previous.entries == first.entries);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }
}
