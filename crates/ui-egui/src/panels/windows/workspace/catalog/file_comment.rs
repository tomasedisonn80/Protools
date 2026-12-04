use crate::{
    import::with_launch_access,
    localization::{error_text, text},
};
use serde_json::json;
use soundcraft_engine::{Engine, file_access};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

type Comment = Result<Option<String>, String>;

#[derive(Default)]
pub(super) struct FileComment {
    shown: Option<(u64, PathBuf, Comment)>,
    job: Option<(u64, PathBuf, Receiver<Comment>)>,
}

impl FileComment {
    pub(super) fn clear(&mut self) {
        self.shown = None;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, asset: u64, path: &Path, available: bool) {
        self.finish();
        if !available {
            self.clear();
            return;
        }
        let refresh = ui.add_enabled(self.job.is_none(), egui::Button::new(text("Refresh File Comment"))).clicked();
        if refresh {
            self.clear();
        }
        let current = self.shown.as_ref().filter(|(id, file, _)| *id == asset && file == path);
        let value = match current.map(|(_, _, result)| result) {
            Some(Ok(Some(comment))) => crate::localized_format!("Embedded file comment: {}", comment),
            Some(Ok(None)) => text("No embedded file comment.").into(),
            Some(Err(error)) => error_text(error),
            None => {
                self.start(ui.ctx(), asset, path);
                text("Reading embedded file comment…").into()
            }
        };
        let label = ui.label(value);
        ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }

    fn start(&mut self, ctx: &egui::Context, asset: u64, path: &Path) {
        if self.job.is_some() {
            return;
        }
        let ctx = ctx.clone();
        let path = path.to_owned();
        let input = path.clone();
        let roots = file_access::current();
        let (send, result) = channel();
        let worker = std::thread::Builder::new().name("workspace-file-comment".into()).spawn(move || {
            let comment = with_launch_access(roots.as_ref(), || {
                let path = crate::dialogs::unicode(&input).map_err(|error| error.to_string())?;
                let value = Engine::default().execute("workspace.file_comment", &json!({"path": path})).map_err(|error| error.to_string())?;
                Ok(value.as_str().map(str::to_owned))
            });
            let _ = send.send(comment);
            ctx.request_repaint();
        });
        match worker {
            Ok(_) => self.job = Some((asset, path, result)),
            Err(error) => self.shown = Some((asset, path, Err(error.to_string()))),
        }
    }

    fn finish(&mut self) {
        let Some((id, path, result)) = &self.job else { return };
        let value = match result.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Reading the embedded file comment stopped unexpectedly.").into()),
        };
        self.shown = Some((*id, path.clone(), value));
        self.job = None;
    }
}
