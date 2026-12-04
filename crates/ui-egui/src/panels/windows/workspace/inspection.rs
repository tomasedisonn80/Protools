use crate::localization::{error_text, text};
use egui::{Pos2, Sense, Stroke, vec2};
use soundcraft_engine::file_access;
use soundcraft_engine::io::{WorkspaceAudioInspection, inspect_workspace_audio};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::SystemTime;

type Completion = Result<Option<WorkspaceAudioInspection>, String>;

#[derive(PartialEq, Eq)]
struct FileVersion {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl FileVersion {
    fn read(path: &Path) -> Result<Self, String> {
        file_access::check_read(path)?;
        let info = std::fs::metadata(path).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            path: path.to_owned(),
            bytes: info.len(),
            modified: info.modified().ok(),
            created: info.created().ok(),
            #[cfg(unix)]
            identity: (info.dev(), info.ino()),
        })
    }
}

struct Worker {
    analyze_tempo: bool,
    canceled: Arc<AtomicBool>,
    result: Receiver<Completion>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

/// One decoded inspection for the selected file, with a single worker and a replaceable request.
#[derive(Default)]
pub(super) struct Inspector {
    selected: Option<FileVersion>,
    report: Option<WorkspaceAudioInspection>,
    error: Option<String>,
    analyzed_tempo: bool,
    queued: Option<bool>,
    worker: Option<Worker>,
}

impl Inspector {
    pub(super) fn clear(&mut self) {
        if let Some(worker) = &self.worker {
            worker.canceled.store(true, Ordering::Relaxed);
        }
        self.selected = None;
        self.report = None;
        self.error = None;
        self.analyzed_tempo = false;
        self.queued = None;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, path: &Path) {
        let version = match FileVersion::read(path) {
            Ok(version) => version,
            Err(error) => {
                self.clear();
                self.finish();
                ui.label(error_text(&error));
                return;
            }
        };
        if self.selected.as_ref() != Some(&version) {
            self.clear();
            self.selected = Some(version);
            self.queued = Some(false);
        }
        self.poll(ui.ctx());
        if let Some(report) = &self.report {
            draw_waveform(ui, report);
        }
        let running = self.worker.as_ref().filter(|worker| !worker.canceled.load(Ordering::Relaxed));
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(running.is_none() && self.queued.is_none(), egui::Button::new(text("Analyze Source Tempo"))).clicked() {
                self.error = None;
                self.queued = Some(true);
                ui.ctx().request_repaint();
            }
            if ui
                .add_enabled(self.analyzed_tempo || running.is_some_and(|worker| worker.analyze_tempo), egui::Button::new(text("Clear Analysis")))
                .clicked()
            {
                if let Some(worker) = running {
                    worker.canceled.store(true, Ordering::Relaxed);
                }
                self.analyzed_tempo = false;
                self.error = None;
                if let Some(report) = &mut self.report {
                    report.bpm = None;
                }
                ui.ctx().request_repaint();
            }
        });
        if let Some(error) = &self.error {
            ui.label(error_text(error));
        } else if let Some(worker) = running {
            let status = ui.label(text(if worker.analyze_tempo { "Analyzing source tempo…" } else { "Reading waveform…" }));
            announce(ui, status.id);
        } else if self.analyzed_tempo && self.report.as_ref().is_none_or(|report| report.bpm.is_none()) {
            let status = ui.label(text("Not enough regular transients to estimate a source tempo."));
            announce(ui, status.id);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.finish();
        if self.worker.is_none()
            && let Some((analyze_tempo, file)) = self.queued.take().zip(self.selected.as_ref())
        {
            match spawn(&file.path, analyze_tempo, ctx.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    fn finish(&mut self) {
        let Some(worker) = &self.worker else { return };
        let result = match worker.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Workspace inspection stopped unexpectedly.").into()),
        };
        let Some(worker) = self.worker.take() else { return };
        if !worker.canceled.load(Ordering::Relaxed) {
            match result {
                Ok(Some(report)) => {
                    self.report = Some(report);
                    self.analyzed_tempo = worker.analyze_tempo;
                }
                Ok(None) => {}
                Err(error) => self.error = Some(error),
            }
        }
    }
}

fn spawn(path: &Path, analyze_tempo: bool, ctx: egui::Context) -> std::io::Result<Worker> {
    let path = path.to_owned();
    let roots = file_access::current();
    let canceled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let (send, result) = channel();
    std::thread::Builder::new().name("workspace-inspect".into()).spawn(move || {
        let read = || inspect_workspace_audio(&path, analyze_tempo, || stop.load(Ordering::Relaxed)).map_err(|error| error.to_string());
        let completion = match roots.as_ref() {
            Some(roots) => file_access::confine(Some(roots), read),
            None => file_access::unconfined(read),
        };
        let _ = send.send(completion);
        ctx.request_repaint();
    })?;
    Ok(Worker { analyze_tempo, canceled, result })
}

fn announce(ui: &egui::Ui, id: egui::Id) {
    ui.ctx().accesskit_node_builder(id, |node| node.set_live(egui::accesskit::Live::Polite));
}

fn draw_waveform(ui: &mut egui::Ui, report: &WorkspaceAudioInspection) {
    ui.label(text("Waveform preview"));
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let color = ui.visuals().strong_text_color();
    let stroke = Stroke::new(1.0, color);
    let painter = ui.painter_at(rect);
    for (column, &(low, high)) in report.waveform.iter().enumerate() {
        let x = rect.left() + (column as f32 + 0.5) / report.waveform.len() as f32 * rect.width();
        let y = |value| rect.center().y - value * rect.height() * 0.5;
        painter.line_segment([Pos2::new(x, y(high)), Pos2::new(x, y(low))], stroke);
    }
    let duration = match (report.bpm, report.duration_beats(), report.duration_seconds()) {
        (Some(bpm), Some(beats), _) => {
            crate::localized_format!("{beats:.2} beats at {bpm:.1} BPM", beats = beats, bpm = bpm)
        }
        (Some(bpm), _, _) => crate::localized_format!("Estimated source tempo: {bpm:.1} BPM", bpm = bpm),
        (_, _, Some(seconds)) => crate::localized_format!("Duration: {seconds:.2} s", seconds = seconds),
        _ => text("Source duration is unavailable.").to_owned(),
    };
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::Canvas);
        node.set_label(text("Waveform preview"));
        node.set_description(&duration);
        node.set_bounds(egui::accesskit::Rect { x0: rect.min.x.into(), y0: rect.min.y.into(), x1: rect.max.x.into(), y1: rect.max.y.into() });
    });
    let caption = ui.label(duration);
    announce(ui, caption.id);
    if report.source_frames.is_none_or(|frames| frames > report.preview_frames as u64) {
        let seconds = report.preview_frames as f64 / f64::from(report.sample_rate);
        ui.small(crate::localized_format!("Showing the first {seconds:.2} s of audio.", seconds = seconds));
    }
}
