use super::{MediaSelection, files::WorkspaceFiles, inspection::Inspector};
use crate::{WorkspaceAssetRatings, localization::text};
use soundcraft_engine::file_access::{self, AutomationRoots};
use soundcraft_engine::io::{can_preview_split_stereo, decode_workspace_preview, decode_workspace_preview_loop, decode_workspace_split_preview};
use soundcraft_playback::Player;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

type Completion = Result<Option<Prepared>, String>;

struct Prepared {
    frames: Vec<[f32; 2]>,
    loop_from: Option<usize>,
}

#[derive(Default)]
pub(crate) struct WorkspacePreview {
    pub(super) selected: Option<PathBuf>,
    pub(super) files: WorkspaceFiles,
    folder: String,
    pending: Option<Request>,
    worker: Option<Worker>,
    playing: Option<PathBuf>,
    error: Option<String>,
    inspection: Inspector,
    selected_online: bool,
    selected_channel_only: bool,
    loop_preview: bool,
    follow_selection: bool,
    space_controls_preview: bool,
    automatic: bool,
    gain_db: f32,
    peaks: [f32; 2],
}

struct Request {
    path: PathBuf,
    start_seconds: f64,
    device_rate: u32,
    roots: Option<Arc<AutomationRoots>>,
    split_stereo: bool,
    looped: bool,
}

struct Worker {
    path: PathBuf,
    device_rate: u32,
    canceled: Arc<AtomicBool>,
    result: Receiver<Completion>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

impl WorkspacePreview {
    pub(super) fn folder_changed(&mut self, folder: &str, player: Option<&Player>) {
        if self.folder != folder {
            self.stop(player);
            folder.clone_into(&mut self.folder);
            self.selected = None;
            self.selected_online = false;
            self.selected_channel_only = false;
            self.files.clear_selection();
        }
    }

    pub(super) fn select(&mut self, path: &Path) {
        self.select_file(path, false, true);
    }

    fn select_file(&mut self, path: &Path, toggle: bool, online: bool) -> bool {
        let picked = if online {
            self.files.select(path, toggle)
        } else {
            self.files.clear_selection();
            Some(path)
        };
        let changed = picked != self.selected.as_deref();
        if changed {
            self.selected_channel_only = false;
        }
        self.selected = picked.map(Path::to_owned);
        let availability_changed = self.selected_online != online;
        self.selected_online = online;
        if changed || availability_changed {
            self.error = None;
        }
        changed || availability_changed
    }

    pub(super) fn follows_selection(&self) -> bool {
        self.follow_selection
    }

    pub(super) fn choose(&mut self, selection: &MediaSelection, toggle: bool, player: Option<&Player>) -> bool {
        let changed = self.select_file(&selection.path, toggle, selection.available);
        if selection.open {
            if self.automatic {
                self.stop(player);
            }
            return false;
        }
        if !self.follow_selection || !changed {
            return false;
        }
        self.stop(player);
        if !selection.available {
            self.error = Some(text("This file is offline and cannot be previewed.").into());
        }
        self.can_audition() && player.is_some_and(|player| !player.silent)
    }

    fn can_audition(&self) -> bool {
        self.selected_online && self.selected.as_deref().is_some_and(is_audio)
    }

    pub(super) fn space_controls_preview(&self) -> bool {
        self.space_controls_preview
    }

    pub(super) fn toggle_audition(&mut self, path: &Path, online: bool, player: Option<&Player>) -> bool {
        if self.loading() || self.playing.is_some() {
            self.stop(player);
            return false;
        }
        if !online || !is_audio(path) || player.is_none_or(|player| player.silent) {
            return false;
        }
        if self.selected.as_deref() != Some(path) || !self.selected_online {
            self.select(path);
            self.inspection.clear();
        }
        true
    }

    pub(crate) fn stop(&mut self, player: Option<&Player>) {
        self.pending = None;
        self.automatic = false;
        self.peaks = [0.0; 2];
        if let Some(worker) = &self.worker {
            worker.canceled.store(true, Ordering::Relaxed);
        }
        if self.playing.take().is_some()
            && let Some(player) = player
        {
            player.stop_file_preview();
        }
        self.finish(None);
        self.error = None;
    }

    pub(super) fn close(&mut self, player: Option<&Player>) {
        self.stop(player);
        self.inspection.clear();
        self.files.clear_selection();
        self.files.folder_creation.close();
    }

    pub(super) fn play(&mut self, player: &Player, automatic: bool) {
        if !self.can_audition() {
            return;
        }
        let Some(path) = self.selected.clone() else { return };
        self.stop(Some(player));
        self.automatic = automatic;
        let split_stereo = !self.selected_channel_only && can_preview_split_stereo(&path);
        self.pending = Some(Request {
            path,
            start_seconds: if automatic { 0.0 } else { self.inspection.start_seconds() },
            device_rate: player.device_rate,
            roots: file_access::current(),
            split_stereo,
            looped: self.loop_preview,
        });
    }

    fn loading(&self) -> bool {
        self.pending.is_some() || self.worker.as_ref().is_some_and(|worker| !worker.canceled.load(Ordering::Relaxed))
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui, player: Option<&Player>, ratings: &mut WorkspaceAssetRatings) -> bool {
        let player = player.filter(|player| !player.silent);
        let audio_selected = self.can_audition();
        self.poll(player, ui.ctx());
        let requested = ui
            .horizontal_wrapped(|ui| {
                let preview = ui
                    .add_enabled(player.is_some() && audio_selected, egui::Button::new(text("Play Preview")))
                    .on_hover_text(text("Play the selected audio file from the waveform start position."))
                    .on_disabled_hover_text(text("Select an audio file and enable an audio output device."));
                if ui.add_enabled(self.loading() || self.playing.is_some(), egui::Button::new(text("Stop Preview"))).clicked() {
                    self.stop(player);
                }
                self.options(ui, player);
                ratings.control(ui, self.selected.as_deref().filter(|_| self.selected_online));
                if self.loading() {
                    ui.label(text("Preparing preview…"));
                } else if let Some(path) = &self.playing {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    ui.label(crate::localized_format!("Previewing {name}", name = name));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                preview.clicked()
            })
            .inner;
        if let Some(error) = &self.error {
            let label = ui.label(crate::localization::error_text(error));
            ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
        requested
    }

    fn options(&mut self, ui: &mut egui::Ui, player: Option<&Player>) {
        ui.menu_button(text("Preview Options"), |ui| {
            if ui.checkbox(&mut self.follow_selection, text("Auto Preview")).changed() && !self.follow_selection && self.automatic {
                self.stop(player);
            }
            ui.checkbox(&mut self.loop_preview, text("Loop Preview"))
                .on_hover_text(text("Repeat the complete file the next time you play a preview."));
            if self.selected.as_deref().is_some_and(can_preview_split_stereo) {
                ui.checkbox(&mut self.selected_channel_only, text("Preview Selected Channel Only"));
            }
            ui.menu_button(text("Space Key in Workspace"), |ui| {
                ui.radio_value(&mut self.space_controls_preview, false, text("Session Playback"));
                ui.radio_value(&mut self.space_controls_preview, true, text("File Preview"));
                ui.label(text("Shift+Space controls the other playback."));
            });
            let slider = egui::Slider::new(&mut self.gain_db, -60.0..=12.0).step_by(1.0).suffix(" dB").text(text("Preview Gain"));
            if ui.add(slider).changed()
                && self.playing.is_some()
                && let Some(player) = player
            {
                player.set_file_preview_gain_db(self.gain_db);
            }
            preview_meter(ui, text("Preview Left"), self.peaks[0]);
            preview_meter(ui, text("Preview Right"), self.peaks[1]);
        });
    }

    pub(super) fn inspection_panel(&mut self, ui: &mut egui::Ui, cache: Option<&Path>, player: Option<&Player>) -> bool {
        if let Some(path) = self.selected.as_deref().filter(|_| self.can_audition()) {
            let audition = egui::Panel::bottom("workspace-audio-inspection").show(ui, |ui| self.inspection.show(ui, path, cache)).inner;
            audition && player.is_some_and(|player| !player.silent)
        } else {
            self.inspection.clear();
            false
        }
    }

    fn poll(&mut self, player: Option<&Player>, ctx: &egui::Context) {
        self.finish(player);
        if self.playing.is_some() {
            if let Some(peaks) = player.and_then(Player::take_file_preview_peaks) {
                self.peaks = peaks;
            }
            if player.is_none_or(|player| !player.file_preview_active()) {
                self.playing = None;
            }
        }
        if self.worker.is_none()
            && let Some(request) = self.pending.take()
        {
            match spawn(request, ctx.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    fn finish(&mut self, player: Option<&Player>) {
        let Some(worker) = &self.worker else { return };
        let result = match worker.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(text("Workspace preview stopped unexpectedly.").into()),
        };
        let Some(worker) = self.worker.take() else { return };
        if worker.canceled.load(Ordering::Relaxed) {
            return;
        }
        match result {
            Ok(Some(prepared)) => {
                let played = player.filter(|player| player.device_rate == worker.device_rate).is_some_and(|player| {
                    player.set_file_preview_gain_db(self.gain_db);
                    match prepared.loop_from {
                        Some(start) => player.loop_file_preview(prepared.frames, start),
                        None => player.play_file_preview(prepared.frames),
                    }
                });
                if played {
                    self.playing = Some(worker.path.clone());
                } else {
                    self.error = Some(text("The audio output changed. Start the preview again.").into());
                }
            }
            Ok(None) => {}
            Err(error) => self.error = Some(error),
        }
    }
}

fn preview_meter(ui: &mut egui::Ui, label: &str, peak: f32) {
    let db = crate::widgets::db_text(soundcraft_dsp::gain_to_db(peak));
    let value = crate::localized_format!("{} dBFS", db);
    let caption = crate::localized_format!("{label} {value}", label = label, value = value);
    let response = ui.add(egui::ProgressBar::new(crate::widgets::level_pos(peak)).text(caption));
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Meter, true, label);
        info.current_text_value = Some(value.clone());
        info
    });
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| craft_audio::DECODE_EXTENSIONS.iter().any(|supported| ext.eq_ignore_ascii_case(supported)))
}

fn spawn(request: Request, ctx: egui::Context) -> std::io::Result<Worker> {
    let Request { path, start_seconds, device_rate, roots, split_stereo, looped } = request;
    let file = path.clone();
    let canceled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let (send, result) = channel();
    std::thread::Builder::new().name("workspace-preview".into()).spawn(move || {
        let decode = || {
            let canceled = || stop.load(Ordering::Relaxed);
            if looped {
                decode_workspace_preview_loop(&file, split_stereo, canceled)
            } else if split_stereo {
                decode_workspace_split_preview(&file, canceled)
            } else {
                decode_workspace_preview(&file, canceled)
            }
            .map_err(|error| error.to_string())
        };
        let decoded = match roots.as_ref() {
            Some(roots) => file_access::confine(Some(roots), decode),
            None => file_access::unconfined(decode),
        };
        let result = decoded.and_then(|audio| {
            audio.filter(|_| !stop.load(Ordering::Relaxed)).map(|audio| prepare(audio, start_seconds, device_rate, looped)).transpose()
        });
        let _ = send.send(result);
        ctx.request_repaint();
    })?;
    Ok(Worker { path, device_rate, canceled, result })
}

fn prepare(mut audio: craft_audio::AudioBuffer, start_seconds: f64, device_rate: u32, looped: bool) -> Result<Prepared, String> {
    if looped {
        let frames = Player::prepare_file_preview_loop(&audio, device_rate).ok_or_else(|| {
            text("This file is too long for loop preview at this output rate. Turn Loop Preview off to audition its beginning.").to_owned()
        })?;
        let start = (start_seconds * f64::from(device_rate)).round() as usize;
        return Ok(Prepared { frames, loop_from: Some(start) });
    }
    let start = (start_seconds * f64::from(audio.sample_rate)).round() as usize;
    let start = start.min(audio.frames().saturating_sub(1));
    if start > 0 {
        for channel in &mut audio.channels {
            drop(channel.drain(..start.min(channel.len())));
        }
    }
    Ok(Prepared { frames: Player::prepare_file_preview(&audio, device_rate), loop_from: None })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{Arc, AtomicBool, PathBuf, Player, Prepared, Worker, WorkspacePreview, channel};

    #[test]
    fn a_canceled_workspace_preview_never_reaches_the_device() {
        let (player, mut render) = Player::callback_fixture(Arc::new(soundcraft_model::Session::default()));
        let (send, result) = channel();
        let worker = Worker { path: PathBuf::from("Pending.wav"), device_rate: 48_000, canceled: Arc::new(AtomicBool::new(false)), result };
        let mut preview = WorkspacePreview { worker: Some(worker), ..WorkspacePreview::default() };
        preview.stop(Some(&player));
        send.send(Ok(Some(Prepared { frames: vec![[0.5, -0.5]; 512], loop_from: None }))).unwrap();
        preview.poll(Some(&player), &egui::Context::default());
        assert!(!preview.loading());
        assert!(!player.file_preview_active());
        let mut output = [1.0; 512];
        render(&mut output);
        assert!(output.iter().all(|sample| *sample == 0.0));
    }
}
