use crate::{
    import::with_launch_access,
    localization::{error_text, text},
};
use serde::Deserialize;
use serde_json::{Value, json};
use soundcraft_engine::{Engine, file_access, io::WorkspaceFileVersion};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

pub(super) type Job = Receiver<Result<Value, String>>;

#[derive(Default)]
pub(super) struct CommentEditor {
    open: Option<Editor>,
    restore_focus: bool,
    saved: Option<PathBuf>,
}

struct Editor {
    path: PathBuf,
    reading: Option<Job>,
    writing: Option<Job>,
    draft: Option<Draft>,
    error: Option<String>,
    focus_field: bool,
}

#[derive(Deserialize)]
struct Draft {
    comment: String,
    revision: WorkspaceFileVersion,
}

impl CommentEditor {
    pub(super) fn control(&mut self, ui: &mut egui::Ui, selected: Option<&Path>) {
        let Some(path) =
            selected.filter(|path| path.extension().is_some_and(|ext| ["wav", "wave", "bwf"].iter().any(|format| ext.eq_ignore_ascii_case(format))))
        else {
            return;
        };
        let button = ui.button(text("Edit File Comment…")).on_hover_text(text("Edit the description embedded in the selected Broadcast Wave file."));
        if std::mem::take(&mut self.restore_focus) {
            button.request_focus();
        }
        if button.clicked() {
            let params = crate::dialogs::unicode(path).map(|path| json!({"path": path})).map_err(|error| error.to_string());
            let job = params.and_then(|params| start(ui.ctx(), "workspace.file_comment_edit_info", params));
            let (reading, error) = match job {
                Ok(job) => (Some(job), None),
                Err(error) => (None, Some(error)),
            };
            self.open = Some(Editor { path: path.to_owned(), reading, writing: None, draft: None, error, focus_field: false });
            self.saved = None;
        }
        if self.saved.as_deref() == Some(path) {
            live_label(ui, text("Embedded file comment saved."));
        }
    }

    pub(super) fn dialog(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(editor) = &mut self.open else { return false };
        if editor.poll() {
            self.saved = Some(editor.path.clone());
            self.finish();
            return true;
        }
        let modal = egui::Modal::new(ui.scope_id().with("workspace-embedded-comment")).show(ui.ctx(), |ui| editor.form(ui));
        if editor.writing.is_none() && (modal.inner || modal.should_close()) {
            self.finish();
        }
        false
    }

    fn finish(&mut self) {
        self.open = None;
        self.restore_focus = true;
    }
}

impl Editor {
    fn poll(&mut self) -> bool {
        if let Some(result) = self.reading.as_ref().and_then(|job| completed(job, text("The embedded file comment operation stopped unexpectedly.")))
        {
            self.reading = None;
            match result.and_then(|value| serde_json::from_value(value).map_err(|error| error.to_string())) {
                Ok(draft) => {
                    self.draft = Some(draft);
                    self.focus_field = true;
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(result) = self.writing.as_ref().and_then(|job| completed(job, text("The embedded file comment operation stopped unexpectedly.")))
        {
            self.writing = None;
            match result {
                Ok(_) => return true,
                Err(error) => self.error = Some(error),
            }
        }
        false
    }

    fn form(&mut self, ui: &mut egui::Ui) -> bool {
        ui.set_width(380.0);
        ui.heading(text("Edit Embedded File Comment"));
        ui.label(self.path.file_name().unwrap_or_default().to_string_lossy());
        let busy = self.reading.is_some() || self.writing.is_some();
        if let Some(draft) = &mut self.draft {
            let label = ui.label(text("Embedded file comment"));
            let field = ui
                .add_enabled(!busy, egui::TextEdit::multiline(&mut draft.comment).desired_rows(3).desired_width(f32::INFINITY))
                .labelled_by(label.id);
            if std::mem::take(&mut self.focus_field) {
                field.request_focus();
            }
        }
        if self.reading.is_some() {
            live_label(ui, text("Reading embedded file comment…"));
        } else if self.writing.is_some() {
            live_label(ui, text("Saving embedded file comment…"));
        }
        if let Some(error) = &self.error {
            live_label(ui, &error_text(error));
        }
        self.actions(ui, busy)
    }

    fn actions(&mut self, ui: &mut egui::Ui, busy: bool) -> bool {
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy && self.draft.is_some(), egui::Button::new(text("Save File Comment"))).clicked()
                && let Some(draft) = &self.draft
            {
                self.error = None;
                match crate::dialogs::unicode(&self.path).map_err(|error| error.to_string()).and_then(|path| {
                    let params = json!({"path": path, "comment": draft.comment, "expected_revision": draft.revision});
                    start(ui.ctx(), "workspace.set_file_comment", params)
                }) {
                    Ok(job) => self.writing = Some(job),
                    Err(error) => self.error = Some(error),
                }
            }
            ui.add_enabled(self.writing.is_none(), egui::Button::new(text("Cancel File Comment"))).clicked()
        })
        .inner
    }
}

pub(super) fn live_label(ui: &mut egui::Ui, content: &str) {
    let label = ui.label(content);
    ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

pub(super) fn start(ctx: &egui::Context, command: &'static str, params: Value) -> Result<Job, String> {
    let ctx = ctx.clone();
    let roots = file_access::current();
    let (send, receive) = channel();
    std::thread::Builder::new()
        .name("workspace-edit-file-metadata".into())
        .spawn(move || {
            let result = with_launch_access(roots.as_ref(), || Engine::default().execute(command, &params).map_err(|error| error.to_string()));
            let _ = send.send(result);
            ctx.request_repaint();
        })
        .map_err(|error| error.to_string())?;
    Ok(receive)
}

pub(super) fn completed(job: &Job, stopped: &str) -> Option<Result<Value, String>> {
    match job.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err(stopped.into())),
    }
}
