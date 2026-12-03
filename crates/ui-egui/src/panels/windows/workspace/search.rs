use crate::localization::text;
use soundcraft_engine::file_access::{self, AutomationRoots};
use soundcraft_engine::io::{WorkspaceMatches, search_workspace};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

type Completion = Result<Option<WorkspaceMatches>, String>;

/// A single worker plus the latest pending request. An older blocked directory read cannot
/// create a growing pool of workers as the user types, and canceled results cannot publish.
#[derive(Default)]
pub(crate) struct WorkspaceSearch {
    pub(super) query: String,
    pub(super) root: String,
    pub(super) result: Option<Result<WorkspaceMatches, String>>,
    generation: u64,
    pending: Option<Request>,
    active: Option<Worker>,
}

struct Request {
    generation: u64,
    folder: PathBuf,
    query: String,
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
    pub(super) fn update(&mut self, root: &str, query_changed: bool, ctx: &egui::Context) {
        if query_changed || self.root != root {
            self.replace_request(root);
        }
        self.finish();
        if self.active.is_none()
            && let Some(request) = self.pending.take()
        {
            match start_worker(request, ctx.clone()) {
                Ok(worker) => self.active = Some(worker),
                Err(error) => self.result = Some(Err(error.to_string())),
            }
        }
    }

    fn replace_request(&mut self, root: &str) {
        self.cancel();
        root.clone_into(&mut self.root);
        let query = self.query.trim();
        if !query.is_empty() {
            self.pending =
                Some(Request { generation: self.generation, folder: PathBuf::from(root), query: query.to_owned(), roots: file_access::current() });
        }
    }

    pub(super) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = &self.active {
            worker.canceled.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.result = None;
    }

    pub(super) fn clear(&mut self) {
        if !self.query.is_empty() || !self.root.is_empty() {
            self.cancel();
            self.query.clear();
            self.root.clear();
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
    let Request { generation, folder, query, roots } = request;
    let canceled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let (tx, result) = channel();
    std::thread::Builder::new().name("workspace-search".into()).spawn(move || {
        let search = || search_workspace(&folder, &query, || stop.load(Ordering::Relaxed)).map_err(|error| error.to_string());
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
        Ok(Some(WorkspaceMatches { paths: vec![PathBuf::from(path)], skipped: 0, limited: false }))
    }

    #[test]
    fn superseded_or_canceled_workspace_search_completions_never_publish() {
        let mut search = WorkspaceSearch { query: "old".into(), ..WorkspaceSearch::default() };
        search.replace_request("Library");
        let (old, old_canceled) = fake_worker(&mut search);
        search.query = "newest".into();
        search.replace_request("Library");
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
        search.replace_request("Library");
        let (abandoned, canceled) = fake_worker(&mut search);
        search.cancel();
        assert!(!search.busy());
        assert!(canceled.load(Ordering::Relaxed));
        abandoned.send(completed("abandoned.wav")).unwrap();
        search.finish();
        assert!(search.result.is_none());
    }
}
