use super::buttons_enabled;
use crate::{SoundApp, localization::text};
use soundcraft_engine::io::UnavailableRecordingTarget;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct RecordingRecovery {
    document: u64,
    failures: Vec<UnavailableRecordingTarget>,
    directory: String,
    error: Option<String>,
}

impl RecordingRecovery {
    pub(super) fn new(document: u64, failures: Vec<UnavailableRecordingTarget>, directory: Option<PathBuf>) -> Self {
        let directory = directory.and_then(|path| path.into_os_string().into_string().ok()).unwrap_or_default();
        Self { document, failures, directory, error: None }
    }

    pub(super) fn show(&mut self, app: &SoundApp, ui: &mut egui::Ui, enter: bool) -> bool {
        ui.label(text("Choose a folder for the affected tracks in this recording."));
        egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
            for failure in &self.failures {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&failure.name);
                    ui.label(crate::localization::error_text(&failure.error));
                });
            }
        });
        let label = ui.label(text("Replacement folder"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.directory).desired_width(300.0)).labelled_by(label.id);
            if let Some(pick) = &app.services.pick_folder
                && ui.button(text("Browse...")).clicked()
                && let Some(folder) = pick(Path::new(if self.directory.is_empty() { "." } else { &self.directory }))
            {
                match folder.into_os_string().into_string() {
                    Ok(path) => {
                        self.directory = path;
                        self.error = None;
                    }
                    Err(_) => self.error = Some(text("The recording folder path must be valid Unicode.").into()),
                }
            }
        });
        if let Some(error) = &self.error {
            ui.label(error);
        }
        buttons_enabled(ui, "Record to This Folder", enter, !self.directory.is_empty())
    }

    pub(super) fn record(&mut self, app: &mut SoundApp) -> bool {
        let tracks: Vec<_> = self.failures.iter().map(|failure| failure.track).collect();
        if app.retry_recording_allocation(self.document, &tracks, Path::new(&self.directory)) || app.dialogs.open.is_some() {
            return false;
        }
        self.error = Some(app.ui.status.clone());
        true
    }
}
