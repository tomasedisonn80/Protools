use crate::localization::{error_text, text};
use serde_json::{Value, json};
use soundcraft_engine::{Engine, file_access};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Default)]
pub(super) struct WorkspaceFiles {
    selected: BTreeSet<PathBuf>,
    active: Option<Receiver<Result<Value, String>>>,
    status: Option<Result<usize, String>>,
}

impl WorkspaceFiles {
    pub(super) fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub(super) fn selected(&self, path: &Path, fallback: Option<&Path>) -> bool {
        if self.selected.is_empty() { fallback == Some(path) } else { self.selected.contains(path) }
    }

    pub(super) fn select(&mut self, path: &Path, toggle: bool) -> Option<&Path> {
        if !toggle {
            self.selected.clear();
        }
        if toggle && self.selected.remove(path) {
            self.selected.first().map(PathBuf::as_path)
        } else {
            self.selected.insert(path.to_owned());
            self.selected.get(path).map(PathBuf::as_path)
        }
    }

    /// True when a completed operation changed the folder listing.
    pub(super) fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let changed = self.finish();
        ui.horizontal_wrapped(|ui| {
            let button = ui.add_enabled(self.active.is_none() && !self.selected.is_empty(), egui::Button::new(text("Duplicate Files")));
            if button.on_hover_text(text("Make copies in the same folder. Ctrl-click or Command-click selects several files.")).clicked() {
                self.start("workspace.duplicate_files", json!({"paths": self.selected}), ui.ctx().clone());
            }
            if self.active.is_some() {
                ui.spinner();
                ui.label(text("Copying Workspace files…"));
            }
            if let Some(status) = &self.status {
                let response = match status {
                    Ok(count) => ui.label(crate::localized_format!("{count} duplicated", count = count)),
                    Err(error) => ui.label(error_text(error)),
                };
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
        });
        changed
    }

    fn start(&mut self, command: &'static str, params: Value, ctx: egui::Context) {
        self.status = None;
        let roots = file_access::current();
        let (send, receive) = channel();
        match std::thread::Builder::new().name("workspace-files".into()).spawn(move || {
            let run = || Engine::default().execute(command, &params).map_err(|error| error.to_string());
            let result = match roots.as_ref() {
                Some(roots) => file_access::confine(Some(roots), run),
                None => file_access::unconfined(run),
            };
            let _ = send.send(result);
            ctx.request_repaint();
        }) {
            Ok(_) => self.active = Some(receive),
            Err(error) => self.status = Some(Err(error.to_string())),
        }
    }

    fn finish(&mut self) -> bool {
        let Some(worker) = &self.active else { return false };
        let result = match worker.try_recv() {
            Ok(result) => result.map(|value| value["paths"].as_array().map_or(0, Vec::len)),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(text("Workspace file operation stopped unexpectedly.").into()),
        };
        self.active = None;
        let changed = result.is_ok();
        self.status = Some(result);
        changed
    }
}
