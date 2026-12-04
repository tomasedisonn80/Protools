use super::{indexing::WorkspaceIndexing, metadata_filters::MetadataFilters};
use crate::localization::text;
use soundcraft_engine::file_access::{self, AutomationRoots};
use soundcraft_engine::io::{
    WorkspaceAudioFilter, WorkspaceMatches, WorkspaceMetadataCriterion, WorkspaceSearchFilters, WorkspaceTextMatch, search_track_presets,
    search_workspace_catalog, search_workspace_library, search_workspace_media,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use web_time::{Duration, Instant};

const CATALOG_REFRESH: Duration = Duration::from_secs(2);

type Completion = Result<Option<WorkspaceMatches>, String>;

/// A single worker plus the latest pending request. An older blocked directory read cannot
/// create a growing pool of workers as the user types, and canceled results cannot publish.
#[derive(Default)]
pub(crate) struct WorkspaceSearch {
    pub(super) query: String,
    pub(super) text_match: WorkspaceTextMatch,
    pub(super) root: String,
    pub(super) result: Option<Result<WorkspaceMatches, String>>,
    pub(super) presets: bool,
    pub(super) selected_preset: Option<PathBuf>,
    pub(super) stereo_only: bool,
    pub(super) sample_rate: String,
    pub(super) index: WorkspaceIndexing,
    pub(super) catalog: bool,
    pub(super) library: bool,
    library_roots: Option<BTreeSet<PathBuf>>,
    refresh_catalog_at: Option<Instant>,
    pub(super) metadata: MetadataFilters,
    generation: u64,
    pending: Option<Request>,
    active: Option<Worker>,
}

struct Request {
    generation: u64,
    folder: PathBuf,
    query: String,
    text_match: WorkspaceTextMatch,
    presets: bool,
    catalog: bool,
    library: Option<BTreeSet<PathBuf>>,
    audio: WorkspaceAudioFilter,
    metadata: Vec<WorkspaceMetadataCriterion>,
    cache: Option<PathBuf>,
    roots: Option<Arc<AutomationRoots>>,
}

struct Worker {
    generation: u64,
    canceled: Arc<AtomicBool>,
    result: Receiver<Completion>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

impl WorkspaceSearch {
    pub(super) fn requested(&self) -> bool {
        !self.query.trim().is_empty() || !self.presets && (self.stereo_only || !self.sample_rate.trim().is_empty() || self.metadata.active())
    }

    pub(super) fn set_library_roots(&mut self, roots: &BTreeSet<PathBuf>) -> bool {
        let desired = self.library.then_some(roots);
        if self.library_roots.as_ref() == desired {
            return false;
        }
        self.library_roots = desired.cloned();
        true
    }

    pub(crate) fn set_preset_mode(&mut self, presets: bool) {
        if self.presets != presets {
            self.clear();
            self.presets = presets;
        }
    }

    pub(super) fn update(&mut self, root: &str, query_changed: bool, cache: Option<&Path>, ctx: &egui::Context) {
        if query_changed || self.root != root {
            self.replace_request(root, cache);
        }
        self.finish();
        if let Some(refresh_at) = self.refresh_catalog_at {
            let now = Instant::now();
            if refresh_at <= now && !self.busy() {
                let retained = self.result.take();
                self.replace_request(root, cache);
                self.result = retained;
            }
            ctx.request_repaint_after(refresh_at.saturating_duration_since(now).max(Duration::from_millis(100)));
        }
        if self.active.is_none()
            && let Some(request) = self.pending.take()
        {
            match start_worker(request, ctx.clone()) {
                Ok(worker) => self.active = Some(worker),
                Err(error) => self.result = Some(Err(error.to_string())),
            }
        }
    }

    fn replace_request(&mut self, root: &str, cache: Option<&Path>) {
        self.cancel();
        root.clone_into(&mut self.root);
        if !self.requested() {
            return;
        }
        let rate = self.sample_rate.trim();
        let sample_rate = if self.presets || rate.is_empty() {
            None
        } else if let Ok(rate) = rate.parse::<u32>()
            && rate > 0
        {
            Some(rate)
        } else {
            self.result = Some(Err(text("Enter the sample rate as a positive whole number in Hz.").into()));
            return;
        };
        let catalog = !self.presets && self.catalog && cache.is_some();
        self.refresh_catalog_at = catalog.then(|| Instant::now() + CATALOG_REFRESH);
        self.pending = Some(Request {
            generation: self.generation,
            folder: PathBuf::from(root),
            query: self.query.trim().to_owned(),
            text_match: self.text_match,
            presets: self.presets,
            catalog,
            library: self.library_roots.clone(),
            audio: WorkspaceAudioFilter { channels: self.stereo_only.then_some(2), sample_rate },
            metadata: self.metadata.criteria(),
            cache: cache.map(Path::to_owned),
            roots: file_access::current(),
        });
    }

    pub(super) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = &self.active {
            worker.canceled.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.refresh_catalog_at = None;
        self.result = None;
        self.selected_preset = None;
    }

    pub(super) fn clear(&mut self) {
        self.index.clear();
        self.catalog = false;
        self.library = false;
        self.library_roots = None;
        self.metadata = MetadataFilters::default();
        if !self.query.is_empty() || !self.root.is_empty() || self.stereo_only || !self.sample_rate.is_empty() {
            self.cancel();
            self.query.clear();
            self.root.clear();
            self.stereo_only = false;
            self.sample_rate.clear();
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.active.as_ref().is_some_and(|worker| worker.generation == self.generation)
    }

    fn finish(&mut self) {
        let Some(worker) = &self.active else { return };
        let result = match worker.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Workspace search stopped unexpectedly.").into()),
        };
        if worker.generation == self.generation {
            self.result = result.transpose();
        }
        self.active = None;
    }
}

fn start_worker(request: Request, ctx: egui::Context) -> std::io::Result<Worker> {
    let Request { generation, folder, query, text_match, presets, catalog, library, audio, metadata, cache, roots } = request;
    let canceled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let (tx, result) = channel();
    std::thread::Builder::new().name("workspace-search".into()).spawn(move || {
        let search = || {
            let canceled = || stop.load(Ordering::Relaxed);
            let filters = WorkspaceSearchFilters { mode: text_match, audio, metadata: &metadata };
            let result = if presets {
                search_track_presets(&folder, &query, canceled)
            } else if let Some(library) = library {
                search_workspace_library(&library, &query, filters, canceled)
            } else if let Some(cache) = cache.as_deref().filter(|_| catalog) {
                search_workspace_catalog(cache, &query, filters, canceled)
            } else {
                search_workspace_media(&folder, &query, filters, cache.as_deref(), canceled)
            };
            result.map_err(|error| error.to_string())
        };
        let completed = match roots.as_ref() {
            Some(roots) => file_access::confine(Some(roots), search),
            None => file_access::unconfined(search),
        };
        let _ = tx.send(completed);
        ctx.request_repaint();
    })?;
    Ok(Worker { generation, canceled, result })
}

#[cfg(test)]
mod tests {
    use super::{Arc, AtomicBool, Completion, Ordering, PathBuf, Worker, WorkspaceMatches, WorkspaceSearch, channel};
    use std::sync::mpsc::Sender;

    fn fake_worker(search: &mut WorkspaceSearch) -> (Sender<Completion>, Arc<AtomicBool>) {
        let request = search.pending.take().unwrap();
        let (send, result) = channel();
        let canceled = Arc::new(AtomicBool::new(false));
        search.active = Some(Worker { generation: request.generation, canceled: Arc::clone(&canceled), result });
        (send, canceled)
    }

    fn completed(path: &str) -> Completion {
        Ok(Some(WorkspaceMatches { paths: vec![PathBuf::from(path)], ..WorkspaceMatches::default() }))
    }

    #[test]
    fn superseded_or_canceled_workspace_search_completions_never_publish() {
        let mut search = WorkspaceSearch { query: "old".into(), ..WorkspaceSearch::default() };
        search.replace_request("Library", None);
        let (old, old_canceled) = fake_worker(&mut search);
        search.query = "newest".into();
        search.replace_request("Library", None);
        assert!(old_canceled.load(Ordering::Relaxed));
        old.send(completed("old.wav")).unwrap();
        search.finish();
        assert!(search.result.is_none());
        assert!(search.busy());
        let (latest, _) = fake_worker(&mut search);
        latest.send(completed("newest.wav")).unwrap();
        search.finish();
        assert_eq!(search.result.as_ref().unwrap().as_ref().unwrap().paths, [PathBuf::from("newest.wav")]);

        search.query = "abandoned".into();
        search.replace_request("Library", None);
        let (abandoned, canceled) = fake_worker(&mut search);
        search.cancel();
        assert!(!search.busy());
        assert!(canceled.load(Ordering::Relaxed));
        abandoned.send(completed("abandoned.wav")).unwrap();
        search.finish();
        assert!(search.result.is_none());
    }
}
