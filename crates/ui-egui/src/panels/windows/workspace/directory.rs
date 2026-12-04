use super::files::{FileDrag, drop_file, file_row};
use crate::{
    WorkspaceAssetFavorites,
    localization::{error_text, text},
};
use soundcraft_engine::file_access::{self, AutomationRoots};
use soundcraft_engine::io::is_workspace_media;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

const PAGE_SIZE: usize = 256;

// Folders come first, then names in case-insensitive order. The original path breaks ties
// without losing distinct entries whose display names compare equal.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Entry {
    file: bool,
    sort_name: String,
    pub(super) path: PathBuf,
}

impl Entry {
    fn new(path: PathBuf, is_dir: bool) -> Self {
        let sort_name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        Self { file: !is_dir, sort_name, path }
    }

    pub(super) fn is_dir(&self) -> bool {
        !self.file
    }
}

enum Anchor<'a> {
    First,
    At(&'a Entry),
    After(&'a Entry),
    Before(&'a Entry),
}

#[derive(Default)]
struct Page {
    entries: Vec<Entry>,
    offset: usize,
    total: usize,
}

impl Page {
    fn read(dir: &str, reveal: Option<&Path>, anchor: Anchor<'_>, favorites: Option<&WorkspaceAssetFavorites>) -> Result<Self, String> {
        file_access::check_read(dir)?;
        let mut page = Self::default();
        let mut entries = BTreeSet::new();
        let mut before = 0;
        for entry in std::fs::read_dir(dir).map_err(|error| error.to_string())?.flatten() {
            let path = entry.path();
            let revealed = reveal == Some(path.as_path());
            let is_dir = !revealed && entry.file_type().is_ok_and(|kind| kind.is_dir());
            if !revealed && (entry.file_name().to_string_lossy().starts_with('.') || !is_dir && !is_workspace_media(&path)) {
                continue;
            }
            if favorites.is_some_and(|favorites| !revealed && (is_dir || !favorites.contains(&path))) || file_access::check_read(&path).is_err() {
                continue;
            }

            page.total += 1;
            let entry = Entry::new(path, is_dir);
            let earlier = match anchor {
                Anchor::First => false,
                Anchor::At(key) | Anchor::Before(key) => entry < *key,
                Anchor::After(key) => entry <= *key,
            };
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
        Ok(page)
    }
}

struct Location<'a> {
    dir: &'a str,
    reveal: Option<&'a Path>,
    favorites: Option<&'a WorkspaceAssetFavorites>,
    roots: Option<Arc<AutomationRoots>>,
    modified: Option<SystemTime>,
}

impl<'a> Location<'a> {
    fn new(dir: &'a str, reveal: Option<&'a Path>, favorites: Option<&'a WorkspaceAssetFavorites>) -> Self {
        let modified = file_access::check_read(dir).ok().and_then(|()| std::fs::metadata(dir).ok()).and_then(|info| info.modified().ok());
        Self { dir, reveal, favorites, roots: file_access::current(), modified }
    }
}

struct Listing {
    dir: String,
    reveal: Option<PathBuf>,
    favorite_revision: Option<u64>,
    roots: Option<Arc<AutomationRoots>>,
    modified: Option<SystemTime>,
    page: Result<Page, String>,
}

impl Listing {
    fn matches(&self, location: &Location<'_>) -> bool {
        let same_roots = match (&self.roots, &location.roots) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        same_roots
            && self.favorite_revision == location.favorites.map(WorkspaceAssetFavorites::revision)
            && self.dir == location.dir
            && self.reveal.as_deref() == location.reveal
            && self.modified == location.modified
    }

    fn load(location: &Location<'_>, anchor: Anchor<'_>) -> Self {
        let mut page = Page::read(location.dir, location.reveal, anchor, location.favorites);
        // A folder may change between painting the navigation and opening the next page.
        if page.as_ref().is_ok_and(|page| page.entries.is_empty() && page.total > 0) {
            page = Page::read(location.dir, location.reveal, Anchor::First, location.favorites);
        }
        Self {
            dir: location.dir.to_owned(),
            reveal: location.reveal.map(Path::to_owned),
            favorite_revision: location.favorites.map(WorkspaceAssetFavorites::revision),
            roots: location.roots.clone(),
            modified: location.modified,
            page,
        }
    }
}

pub(super) enum Action {
    Select(Entry, bool),
    Transfer(FileDrag, PathBuf),
}

/// Show a bounded page of sorted directory entries. Scanning can count the entire folder
/// without retaining it, and the current page is reused until the directory changes.
pub(super) fn show(
    ui: &mut egui::Ui,
    dir: &str,
    reveal: Option<&Path>,
    scroll_to_reveal: bool,
    reload: bool,
    favorites: Option<&WorkspaceAssetFavorites>,
    selected: impl Fn(&Path) -> bool,
) -> Option<Action> {
    let location = Location::new(dir, reveal, favorites);
    let cache_id = ui.scope_id().with("workspace-directory-listing");
    let cached =
        ui.ctx().data(|data| data.get_temp::<Arc<Listing>>(cache_id)).filter(|listing| listing.matches(&location) && !scroll_to_reveal && !reload);
    let mut reset_scroll = cached.is_none();
    let mut listing = cached.unwrap_or_else(|| {
        let entry = reveal.map(|path| Entry::new(path.to_owned(), false));
        Arc::new(Listing::load(&location, entry.as_ref().map_or(Anchor::First, Anchor::At)))
    });

    if let Ok(page) = &listing.page {
        let anchor = ui
            .horizontal_wrapped(|ui| {
                let previous = ui.add_enabled(page.offset > 0, egui::Button::new(text("Previous Page")));
                let next = ui.add_enabled(page.offset + page.entries.len() < page.total, egui::Button::new(text("Next Page")));
                if previous.clicked() {
                    page.entries.first().map(Anchor::Before)
                } else if next.clicked() {
                    page.entries.last().map(Anchor::After)
                } else {
                    None
                }
            })
            .inner;
        if let Some(anchor) = anchor {
            listing = Arc::new(Listing::load(&location, anchor));
            reset_scroll = true;
            ui.ctx().request_repaint();
        }
    }
    if reset_scroll {
        ui.ctx().data_mut(|data| data.insert_temp(cache_id, Arc::clone(&listing)));
    }

    let page = match &listing.page {
        Ok(page) => page,
        Err(error) => {
            ui.label(error_text(error));
            return None;
        }
    };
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

    let mut scroll = egui::ScrollArea::vertical().id_salt("workspace-directory-rows");
    if reset_scroll {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    let mut action = None;
    scroll.show(ui, |ui| {
        for entry in &page.entries {
            let path = entry.path.as_path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let icon = if entry.is_dir() {
                "📁"
            } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("aaf")) {
                "📄"
            } else {
                "🔊"
            };
            let row = ui
                .push_id(path, |ui| {
                    let label = format!("{icon} {name}");
                    if entry.is_dir() { ui.selectable_label(selected(path), label) } else { file_row(ui, selected(path), label, path) }
                })
                .inner;
            if entry.is_dir()
                && let Some(file) = drop_file(ui, &row)
            {
                action = Some(Action::Transfer(file, path.to_owned()));
                break;
            }
            if scroll_to_reveal && reveal == Some(path) {
                row.scroll_to_me(Some(egui::Align::Center));
            } else if row.gained_focus() {
                row.scroll_to_me(None);
            }
            let open = super::row_opened(ui, &row);
            if row.clicked() || open {
                action = Some(Action::Select(entry.clone(), open));
            }
        }
    });
    action
}
