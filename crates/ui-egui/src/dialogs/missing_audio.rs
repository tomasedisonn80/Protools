use super::{DialogCommand, buttons_enabled, unicode};
use crate::{
    SoundApp,
    localization::{error_text, text},
};
use serde_json::json;
use soundcraft_engine::file_access;
use soundcraft_engine::io::{AudioCandidate, AudioCandidateKind, MissingAudioReport, MissingAudioSearch, MissingAudioSource};
use soundcraft_model::SourceId;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};

#[derive(Debug)]
struct SearchWorker {
    canceled: Arc<AtomicBool>,
    result: Receiver<Result<Option<MissingAudioReport>, String>>,
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
struct Choice {
    source: SourceId,
    path: String,
    fingerprint: String,
}

#[derive(Debug)]
pub struct MissingAudioFinder {
    source: Option<SourceId>,
    roots: Vec<PathBuf>,
    location: String,
    worker: Option<SearchWorker>,
    report: Option<Arc<MissingAudioReport>>,
    selected: Option<Choice>,
    error: Option<String>,
}

impl Clone for MissingAudioFinder {
    fn clone(&self) -> Self {
        Self {
            source: self.source,
            roots: self.roots.clone(),
            location: self.location.clone(),
            worker: None,
            report: self.report.clone(),
            selected: self.selected.clone(),
            error: self.error.clone(),
        }
    }
}

impl MissingAudioFinder {
    pub(super) fn new(source: Option<SourceId>, location: String) -> Self {
        Self { source, roots: Vec::new(), location, worker: None, report: None, selected: None, error: None }
    }

    pub(super) fn show(&mut self, app: &SoundApp, ui: &mut egui::Ui) -> Option<DialogCommand> {
        self.finish();
        ui.set_min_width(520.0);
        self.folder_controls(app, ui);
        if self.selected.as_ref().is_some_and(|choice| app.engine.session().pool.contains(choice.source)) {
            self.selected = None;
        }
        if let Some(report) = &self.report {
            show_report(app, ui, report, &mut self.selected);
        }
        if let Some(error) = &self.error {
            let response = ui.label(error_text(error));
            announce(ui, response.id);
        }
        if buttons_enabled(ui, "Confirm Selected Audio Link", false, self.selected.is_some()) {
            let choice = self.selected.as_ref()?;
            return Some((
                "file.confirm_audio_relink".into(),
                json!({"source": choice.source, "path": choice.path, "fingerprint": choice.fingerprint}),
            ));
        }
        None
    }

    fn folder_controls(&mut self, app: &SoundApp, ui: &mut egui::Ui) {
        ui.add_enabled_ui(self.worker.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(text("Search folder"));
                ui.text_edit_singleline(&mut self.location).labelled_by(label.id);
                if ui.button(text("Add Folder")).clicked() && !self.location.trim().is_empty() {
                    self.add_folder(PathBuf::from(&self.location));
                }
                if ui.button(text("Choose Folder…")).clicked()
                    && let Some(dir) = app.services.pick_folder.as_ref().and_then(|pick| pick(Path::new(&self.location)))
                {
                    match unicode(&dir) {
                        Ok(path) => {
                            self.location = path.to_owned();
                            self.add_folder(dir);
                        }
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            });
            egui::ScrollArea::vertical().id_salt("missing-audio-folders").max_height(96.0).show(ui, |ui| {
                let mut remove = None;
                for (index, dir) in self.roots.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(dir.to_string_lossy());
                            let name = crate::localized_format!("Remove Folder {}", dir.display());
                            if ui.button(text("Remove Folder")).accessible_name(name).clicked() {
                                remove = Some(index);
                            }
                        })
                    });
                }
                if let Some(index) = remove {
                    self.roots.remove(index);
                    self.invalidate_report();
                }
            });
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.roots.is_empty() && self.worker.is_none(), egui::Button::new(text("Search Folders"))).clicked() {
                self.invalidate_report();
                let search = MissingAudioSearch::new(app.engine.session(), self.source);
                match start_search(search, self.roots.clone(), ui.ctx().clone()) {
                    Ok(worker) => self.worker = Some(worker),
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            if let Some(worker) = &self.worker {
                let canceled = worker.canceled.load(Ordering::Relaxed);
                ui.spinner();
                let status = ui.label(text(if canceled { "Stopping search…" } else { "Searching for missing audio…" }));
                announce(ui, status.id);
                if ui.add_enabled(!canceled, egui::Button::new(text("Cancel Search"))).clicked() {
                    worker.canceled.store(true, Ordering::Relaxed);
                }
            }
        });
    }

    fn add_folder(&mut self, dir: PathBuf) {
        if !self.roots.contains(&dir) {
            self.roots.push(dir);
            self.invalidate_report();
        }
    }

    fn invalidate_report(&mut self) {
        self.report = None;
        self.selected = None;
        self.error = None;
    }

    fn finish(&mut self) {
        let Some(worker) = &self.worker else { return };
        let result = match worker.result.try_recv() {
            Ok(report) => report,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Missing audio search stopped unexpectedly.").into()),
        };
        if !worker.canceled.load(Ordering::Relaxed) {
            match result {
                Ok(report) => self.report = report.map(Arc::new),
                Err(error) => self.error = Some(error),
            }
        }
        self.worker = None;
    }
}

fn start_search(search: MissingAudioSearch, roots: Vec<PathBuf>, ctx: egui::Context) -> std::io::Result<SearchWorker> {
    let canceled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let scope = file_access::current();
    let (send, result) = channel();
    std::thread::Builder::new().name("missing-audio-search".into()).spawn(move || {
        let read = || search.scan(&roots, || stop.load(Ordering::Relaxed)).map_err(|error| error.to_string());
        let completion = match scope.as_ref() {
            Some(roots) => file_access::confine(Some(roots), read),
            None => file_access::unconfined(read),
        };
        let _ = send.send(completion);
        ctx.request_repaint();
    })?;
    Ok(SearchWorker { canceled, result })
}

fn show_report(app: &SoundApp, ui: &mut egui::Ui, report: &MissingAudioReport, selected: &mut Option<Choice>) {
    let offline = |row: &&MissingAudioSource| !app.engine.session().pool.contains(row.source);
    let has_candidate = |row: &MissingAudioSource| row.candidates.iter().any(|candidate| candidate.fingerprint.is_some());
    let available = report.sources.iter().filter(offline).filter(|row| has_candidate(row));
    let unresolved = report.sources.iter().filter(offline).filter(|row| !has_candidate(row));
    let count = crate::localized_format!(
        "{found} sources with candidates · {missing} unresolved",
        found = available.clone().count(),
        missing = unresolved.clone().count()
    );
    let status = ui.label(count);
    announce(ui, status.id);
    if report.limited {
        ui.label(text("Search limit reached. Choose smaller folders to check more files."));
    }
    if report.skipped > 0 {
        ui.label(text("Some files or folders could not be read."));
    }
    egui::ScrollArea::vertical().id_salt("missing-audio-report").max_height(340.0).show(ui, |ui| {
        ui.strong(text("Sources with candidates"));
        for row in available {
            source_rows(ui, row, selected);
        }
        ui.separator();
        ui.strong(text("Unresolved sources"));
        for row in unresolved {
            source_rows(ui, row, selected);
        }
    });
}

fn source_rows(ui: &mut egui::Ui, row: &MissingAudioSource, selected: &mut Option<Choice>) {
    ui.push_id(row.source, |ui| {
        ui.label(&row.name);
        ui.small(&row.stored_path);
        for candidate in &row.candidates {
            ui.push_id(&candidate.path, |ui| {
                let chosen = selected.as_ref().is_some_and(|choice| choice.source == row.source && choice.path == candidate.path);
                let radio = ui.add_enabled(candidate.fingerprint.is_some(), egui::RadioButton::new(chosen, &candidate.path));
                if radio.clicked()
                    && let Some(fingerprint) = &candidate.fingerprint
                {
                    *selected = Some(Choice { source: row.source, path: candidate.path.clone(), fingerprint: fingerprint.clone() });
                }
                ui.small(candidate_details(candidate));
            });
        }
    });
}

fn candidate_details(candidate: &AudioCandidate) -> String {
    let status = text(match candidate.kind {
        AudioCandidateKind::ExactIdentity => "Saved audio identity matches",
        AudioCandidateKind::CompatibleSubstitute => "Compatible substitute. Original audio identity unavailable.",
        AudioCandidateKind::DifferentIdentity => "Different audio identity",
        AudioCandidateKind::IncompatibleAudio => "Incompatible audio properties",
    });
    let rate = candidate.sample_rate;
    let channels = candidate.channels;
    match candidate.frames.filter(|_| rate > 0) {
        Some(frames) => crate::localized_format!(
            "{status} · {seconds:.2} s · {rate} Hz · {channels} ch",
            status = status,
            seconds = frames as f64 / f64::from(rate),
            rate = rate,
            channels = channels
        ),
        None => {
            crate::localized_format!("{status} · Duration unavailable · {rate} Hz · {channels} ch", status = status, rate = rate, channels = channels)
        }
    }
}

fn announce(ui: &egui::Ui, id: egui::Id) {
    ui.ctx().accesskit_node_builder(id, |node| node.set_live(egui::accesskit::Live::Polite));
}
