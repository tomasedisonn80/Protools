use crate::localization::{error_text, text};
use serde::Deserialize;
use serde_json::{Value, json};
use soundcraft_engine::{Engine, file_access};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Clone)]
pub(super) struct FileDrag(pub(super) PathBuf);

pub(super) fn file_row(ui: &mut egui::Ui, selected: bool, label: impl Into<egui::WidgetText>, path: &Path) -> egui::Response {
    let button = egui::Button::selectable(selected, label);
    if cfg!(target_arch = "wasm32") {
        return ui.add(button);
    }
    let response = ui.add(button.sense(egui::Sense::click_and_drag()));
    if response.drag_started() {
        response.dnd_set_drag_payload(FileDrag(path.to_owned()));
    }
    response
}

pub(super) fn drop_file(ui: &egui::Ui, response: &egui::Response) -> Option<FileDrag> {
    if response.dnd_hover_payload::<FileDrag>().is_some() {
        ui.painter().rect_stroke(response.rect, 2.0, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    response.dnd_release_payload::<FileDrag>().map(|drag| (*drag).clone())
}

struct Transfer {
    path: PathBuf,
    folder: PathBuf,
    copy: bool,
}

#[derive(Deserialize)]
#[serde(tag = "status", content = "path", rename_all = "snake_case")]
enum TransferResult {
    Moved(PathBuf),
    Copied(PathBuf),
    Conflict(PathBuf),
    Unchanged,
}

enum Outcome {
    Duplicated(usize),
    Moved(PathBuf),
    Copied(PathBuf),
    Unchanged,
}

struct Worker {
    receive: Receiver<Result<Value, String>>,
    transfer: Option<Transfer>,
}

#[derive(Default)]
pub(super) struct WorkspaceFiles {
    comment: super::file_comment::CommentEditor,
    channel_names: super::channel_names::ChannelNameEditor,
    pub(super) folder_creation: super::folder_creation::FolderCreation,
    selected: BTreeSet<PathBuf>,
    active: Option<Worker>,
    status: Option<Result<Outcome, String>>,
    conflict: Option<(Transfer, PathBuf)>,
}

impl WorkspaceFiles {
    pub(super) fn paths(&self) -> &BTreeSet<PathBuf> {
        &self.selected
    }

    pub(super) fn folder_and_selection(&mut self) -> (&mut super::folder_creation::FolderCreation, &BTreeSet<PathBuf>) {
        (&mut self.folder_creation, &self.selected)
    }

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

    pub(super) fn transfer(&mut self, ui: &egui::Ui, FileDrag(path): FileDrag, folder: PathBuf) {
        if !self.can_start() {
            return;
        }
        let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
        let copy = ui.input(|input| if mac { input.modifiers.alt } else { input.modifiers.ctrl });
        self.start_transfer(Transfer { path, folder, copy }, false, ui.ctx().clone());
    }

    /// True when a completed operation changed the folder listing.
    pub(super) fn controls(&mut self, ui: &mut egui::Ui, folder: &Path, services: &crate::services::Services) -> bool {
        let changed = self.finish();
        ui.horizontal_wrapped(|ui| {
            let button = ui.add_enabled(self.can_start() && !self.selected.is_empty(), egui::Button::new(text("Duplicate Files")));
            if button.on_hover_text(text("Make copies in the same folder. Ctrl-click or Command-click selects several files.")).clicked() {
                match serde_json::to_value(&self.selected) {
                    Ok(paths) => self.start("workspace.duplicate_files", json!({"paths": paths}), None, ui.ctx().clone()),
                    Err(error) => self.status = Some(Err(error.to_string())),
                }
            }
            if let Some(pick) = &services.pick_folder {
                let ready = self.can_start();
                let dragging = egui::DragAndDrop::has_payload_of_type::<FileDrag>(ui.ctx());
                let button = ui.add_enabled(ready && (dragging || self.selected.len() == 1), egui::Button::new(text("Transfer to Folder…")));
                let button = button.on_hover_text(text("Move on the same volume or copy to another volume. Hold Ctrl or Option to copy."));
                let source = ready
                    .then(|| drop_file(ui, &button))
                    .flatten()
                    .or_else(|| self.selected.first().filter(|_| button.clicked() && self.selected.len() == 1).cloned().map(FileDrag));
                if let Some(source) = source
                    && let Some(destination) = pick(folder)
                {
                    self.transfer(ui, source, destination);
                }
            }
            let selected = self.selected.first().filter(|_| self.selected.len() == 1 && self.active.is_none()).map(PathBuf::as_path);
            self.comment.control(ui, selected);
            self.channel_names.control(ui, selected);
            if self.active.is_some() {
                ui.spinner();
                ui.label(text("Working on Workspace files…"));
            }
            if let Some(status) = &self.status {
                let label = match status {
                    Ok(Outcome::Duplicated(count)) => crate::localized_format!("{count} duplicated", count = count),
                    Ok(Outcome::Moved(path)) => crate::localized_format!("Moved to {path}", path = path.display()),
                    Ok(Outcome::Copied(path)) => crate::localized_format!("Copied to {path}", path = path.display()),
                    Ok(Outcome::Unchanged) => text("The file is already in that folder.").into(),
                    Err(error) => error_text(error),
                };
                let response = ui.label(label);
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
        });
        if let Some((_, target)) = &self.conflict {
            let response = ui.label(crate::localized_format!("A file already exists at {path}.", path = target.display()));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
            ui.horizontal(|ui| {
                if ui.button(text("Keep Both")).clicked()
                    && let Some((transfer, _)) = self.conflict.take()
                {
                    self.start_transfer(transfer, true, ui.ctx().clone());
                }
                if ui.button(text("Cancel")).clicked() {
                    self.conflict = None;
                }
            });
        }
        let comment_saved = self.comment.dialog(ui);
        let channel_saved = self.channel_names.dialog(ui);
        comment_saved || channel_saved || changed
    }

    fn can_start(&self) -> bool {
        self.active.is_none() && self.conflict.is_none()
    }

    fn start_transfer(&mut self, transfer: Transfer, keep_both: bool, ctx: egui::Context) {
        let path = crate::dialogs::unicode(&transfer.path);
        let folder = crate::dialogs::unicode(&transfer.folder);
        let (path, folder) = match (path, folder) {
            (Ok(path), Ok(folder)) => (path, folder),
            (Err(error), _) | (_, Err(error)) => {
                self.status = Some(Err(error.to_string()));
                return;
            }
        };
        let params = json!({"path": path, "folder": folder, "copy": transfer.copy, "keep_both": keep_both});
        self.start("workspace.transfer_file", params, Some(transfer), ctx);
    }

    fn start(&mut self, command: &'static str, params: Value, transfer: Option<Transfer>, ctx: egui::Context) {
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
            Ok(_) => self.active = Some(Worker { receive, transfer }),
            Err(error) => self.status = Some(Err(error.to_string())),
        }
    }

    fn finish(&mut self) -> bool {
        let Some(worker) = &self.active else { return false };
        let result = match worker.receive.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(text("Workspace file operation stopped unexpectedly.").into()),
        };
        let transfer = self.active.take().and_then(|worker| worker.transfer);
        self.status = Some(match (result, transfer) {
            (Ok(value), Some(transfer)) => match serde_json::from_value::<TransferResult>(value) {
                Ok(TransferResult::Moved(path)) => {
                    self.selected.remove(&transfer.path);
                    Ok(Outcome::Moved(path))
                }
                Ok(TransferResult::Copied(path)) => Ok(Outcome::Copied(path)),
                Ok(TransferResult::Unchanged) => Ok(Outcome::Unchanged),
                Ok(TransferResult::Conflict(path)) => {
                    self.conflict = Some((transfer, path));
                    return false;
                }
                Err(error) => Err(error.to_string()),
            },
            (Ok(value), None) => Ok(Outcome::Duplicated(value["paths"].as_array().map_or(0, Vec::len))),
            (Err(error), _) => Err(error),
        });
        matches!(self.status, Some(Ok(Outcome::Duplicated(_) | Outcome::Moved(_) | Outcome::Copied(_))))
    }
}
