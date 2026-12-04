use crate::{
    localization::{error_text, text},
    media_tasks::{IndexPriority, IndexWait},
};
use soundcraft_engine::{
    file_access,
    io::{WorkspaceIndexReport, refresh_workspace_index},
};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};

struct Worker {
    canceled: Arc<AtomicBool>,
    waiting: Arc<AtomicBool>,
    priority: IndexPriority,
    result: Receiver<Result<Option<WorkspaceIndexReport>, String>>,
}

impl Worker {
    fn cancel(&self) {
        self.canceled.store(true, Ordering::Relaxed);
        self.priority.wake();
    }

    fn status(&self) -> &'static str {
        if self.canceled.load(Ordering::Relaxed) {
            text("Stopping media indexing…")
        } else if self.waiting.load(Ordering::Relaxed) {
            match self.priority.reason() {
                Some(IndexWait::Playback) => text("Index deferred during playback"),
                Some(IndexWait::PriorityCopy) => text("Index paused for priority copy"),
                None => text("Resuming audio indexing…"),
            }
        } else {
            text("Indexing audio metadata…")
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
pub(super) struct WorkspaceIndexing {
    root: String,
    report: Option<Result<WorkspaceIndexReport, String>>,
    active: Option<Worker>,
}

impl WorkspaceIndexing {
    pub(super) fn clear(&mut self) {
        self.cancel();
        self.root.clear();
        self.report = None;
        self.finish();
    }

    fn cancel(&self) {
        if let Some(worker) = &self.active {
            worker.cancel();
        }
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui, root: &str, cache: &Path, catalog: &mut bool, priority: &IndexPriority) -> bool {
        if self.root != root {
            self.clear();
            root.clone_into(&mut self.root);
        }
        let refreshed = self.finish();
        let changed = ui
            .horizontal_wrapped(|ui| {
                let ready = self.active.is_none();
                let update = ui.add_enabled(ready, egui::Button::new(text("Update Media Index"))).clicked();
                let rebuild = ui.add_enabled(ready, egui::Button::new(text("Rebuild Media Index"))).clicked();
                if update || rebuild {
                    self.report = None;
                    match start(PathBuf::from(root), cache.to_owned(), rebuild, ui.ctx().clone(), priority.clone()) {
                        Ok(worker) => self.active = Some(worker),
                        Err(error) => self.report = Some(Err(error.to_string())),
                    }
                }
                if let Some(worker) = &self.active {
                    let canceled = worker.canceled.load(Ordering::Relaxed);
                    ui.spinner();
                    let status = ui.label(worker.status());
                    announce(ui, status.id);
                    if ui.add_enabled(!canceled, egui::Button::new(text("Cancel Indexing"))).clicked() {
                        self.cancel();
                    }
                }
                ui.checkbox(catalog, text("Search Indexed Libraries"))
                    .on_hover_text(text("Search files from all indexed folders, including offline media."))
                    .changed()
            })
            .inner;
        match &self.report {
            Some(Ok(report)) => show_report(ui, report),
            Some(Err(error)) => {
                let response = ui.label(error_text(error));
                announce(ui, response.id);
            }
            None => {}
        }
        refreshed || changed
    }

    fn finish(&mut self) -> bool {
        let Some(worker) = &self.active else { return false };
        let result = match worker.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(text("Workspace indexing stopped unexpectedly.").into()),
        };
        let canceled = worker.canceled.load(Ordering::Relaxed);
        self.active = None;
        if canceled {
            return false;
        }
        self.report = result.transpose();
        self.report.as_ref().is_some_and(Result::is_ok)
    }
}

fn show_report(ui: &mut egui::Ui, report: &WorkspaceIndexReport) {
    let response = ui.label(crate::localized_format!(
        "{indexed} indexed · {probed} read · {reused} reused · {removed} removed",
        indexed = report.indexed,
        probed = report.probed,
        reused = report.reused,
        removed = report.removed,
    ));
    announce(ui, response.id);
    if report.unavailable > 0 {
        ui.label(text("Some files or folders could not be read."));
    }
    if report.limited {
        ui.label(text("Index limit reached. Choose a smaller folder to index all its files."));
    }
}

fn start(root: PathBuf, cache: PathBuf, force: bool, ctx: egui::Context, priority: IndexPriority) -> std::io::Result<Worker> {
    let roots = file_access::current();
    let canceled = Arc::new(AtomicBool::new(false));
    let waiting = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let paused = Arc::clone(&waiting);
    let gate = priority.clone();
    let (send, result) = channel();
    std::thread::Builder::new().name("workspace-index".into()).spawn(move || {
        let refresh = || refresh_workspace_index(&root, &cache, force, || gate.checkpoint(&stop, &paused, &ctx)).map_err(|error| error.to_string());
        let completed = match roots.as_ref() {
            Some(roots) => file_access::confine(Some(roots), refresh),
            None => file_access::unconfined(refresh),
        };
        let _ = send.send(completed);
        ctx.request_repaint();
    })?;
    Ok(Worker { canceled, waiting, priority, result })
}

fn announce(ui: &egui::Ui, id: egui::Id) {
    ui.ctx().accesskit_node_builder(id, |node| node.set_live(egui::accesskit::Live::Polite));
}
