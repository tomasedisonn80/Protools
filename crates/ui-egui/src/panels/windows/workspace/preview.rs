use super::{MediaSelection, files::WorkspaceFiles, inspection::Inspector};
use crate::{WorkspaceAssetRatings, localization::text};
use soundcraft_engine::file_access::{self, AutomationRoots};
use soundcraft_engine::io::{
    can_preview_split_stereo, decode_workspace_preview, decode_workspace_preview_at_tempo, decode_workspace_preview_loop,
    decode_workspace_split_preview,
};
use soundcraft_model::Session;
use soundcraft_playback::Player;
use soundcraft_time::Samples;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

type Completion = Result<Option<Prepared>, String>;

struct Prepared {
    frames: Vec<[f32; 2]>,
    loop_from: Option<usize>,
    matched_tempo: bool,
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
    match_session_tempo: bool,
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
    tempo: Option<TempoAudition>,
}

struct Worker {
    path: PathBuf,
    device_rate: u32,
    canceled: Arc<AtomicBool>,
    tempo: Option<TempoAudition>,
    result: Receiver<Completion>,
}

struct TempoAudition {
    session: Arc<Session>,
    stopped_at: Samples,
    bpm: f64,
}

impl TempoAudition {
    fn target(session: &Session, player: &Player, stopped_at: Samples) -> (f64, Option<Samples>) {
        let playing = player.is_playing();
        let sample = if playing { player.position() } else { stopped_at }.max(0);
        let tempo = &session.tempo;
        let tick = tempo.samples_to_ticks(sample, session.sample_rate);
        let next_bar = playing.then(|| tempo.bar_start_tick(tempo.bar_beat_at_tick(tick).bar.saturating_add(1)));
        (tempo.tempo_at_tick(next_bar.unwrap_or(tick)), next_bar.map(|tick| tempo.tick_to_samples(tick, session.sample_rate)))
    }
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

    pub(super) fn play(&mut self, player: &Player, automatic: bool, session: Arc<Session>, stopped_at: Samples) {
        if !self.can_audition() {
            return;
        }
        let Some(path) = self.selected.clone() else { return };
        self.stop(Some(player));
        self.automatic = automatic;
        let split_stereo = !self.selected_channel_only && can_preview_split_stereo(&path);
        let tempo = self.match_session_tempo.then(|| {
            let (bpm, _) = TempoAudition::target(&session, player, stopped_at);
            TempoAudition { session, stopped_at, bpm }
        });
        self.pending = Some(Request {
            path,
            start_seconds: if automatic { 0.0 } else { self.inspection.start_seconds() },
            device_rate: player.device_rate,
            roots: file_access::current(),
            split_stereo,
            looped: self.loop_preview,
            tempo,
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
                    if player.is_some_and(Player::file_preview_waiting_for_downbeat) {
                        let response = ui.label(text("Waiting for the session downbeat…"));
                        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
                    } else {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.label(crate::localized_format!("Previewing {name}", name = name));
                    }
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
            ui.checkbox(&mut self.match_session_tempo, text("Match Session Tempo"))
                .on_hover_text(text("Play tagged WAV loops on the session downbeat, starting at the first beat of the file."));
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
                let Some(player) = player.filter(|player| player.device_rate == worker.device_rate) else {
                    self.error = Some(text("The audio output changed. Start the preview again.").into());
                    return;
                };
                let mut downbeat = None;
                if prepared.matched_tempo
                    && let Some(tempo) = &worker.tempo
                {
                    let (now_bpm, next_downbeat) = TempoAudition::target(&tempo.session, player, tempo.stopped_at);
                    if (now_bpm - tempo.bpm).abs() > 1e-6 {
                        self.error = Some(text("The playback tempo changed. Start the preview again.").into());
                        return;
                    }
                    downbeat = next_downbeat;
                }
                player.set_file_preview_gain_db(self.gain_db);
                let played = match (downbeat, prepared.loop_from) {
                    (Some(downbeat), repeat) => player.play_file_preview_on_downbeat(prepared.frames, repeat.is_some(), downbeat),
                    (None, Some(start)) => player.loop_file_preview(prepared.frames, start),
                    (None, None) => player.play_file_preview(prepared.frames),
                };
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
    let Request { path, start_seconds, device_rate, roots, split_stereo, looped, tempo } = request;
    let bpm = tempo.as_ref().map(|tempo| tempo.bpm);
    let file = path.clone();
    let canceled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&canceled);
    let (send, result) = channel();
    std::thread::Builder::new().name("workspace-preview".into()).spawn(move || {
        let decode = || {
            let canceled = || stop.load(Ordering::Relaxed);
            if let Some(bpm) = bpm {
                return decode_workspace_preview_at_tempo(&file, split_stereo, looped, bpm, canceled).map_err(|error| error.to_string());
            }
            if looped {
                decode_workspace_preview_loop(&file, split_stereo, canceled)
            } else if split_stereo {
                decode_workspace_split_preview(&file, canceled)
            } else {
                decode_workspace_preview(&file, canceled)
            }
            .map(|audio| audio.map(|audio| (audio, false)))
            .map_err(|error| error.to_string())
        };
        let decoded = match roots.as_ref() {
            Some(roots) => file_access::confine(Some(roots), decode),
            None => file_access::unconfined(decode),
        };
        let result = decoded.and_then(|audio| {
            audio
                .filter(|_| !stop.load(Ordering::Relaxed))
                .map(|(audio, matched)| prepare(audio, if matched { 0.0 } else { start_seconds }, device_rate, looped, matched))
                .transpose()
        });
        let _ = send.send(result);
        ctx.request_repaint();
    })?;
    Ok(Worker { path, device_rate, canceled, tempo, result })
}

fn prepare(mut audio: craft_audio::AudioBuffer, start_seconds: f64, device_rate: u32, looped: bool, matched_tempo: bool) -> Result<Prepared, String> {
    if looped {
        let frames = Player::prepare_file_preview_loop(&audio, device_rate).ok_or_else(|| {
            text("This file is too long for loop preview at this output rate. Turn Loop Preview off to audition its beginning.").to_owned()
        })?;
        let start = (start_seconds * f64::from(device_rate)).round() as usize;
        return Ok(Prepared { frames, loop_from: Some(start), matched_tempo });
    }
    let start = (start_seconds * f64::from(audio.sample_rate)).round() as usize;
    let start = start.min(audio.frames().saturating_sub(1));
    if start > 0 {
        for channel in &mut audio.channels {
            drop(channel.drain(..start.min(channel.len())));
        }
    }
    Ok(Prepared { frames: Player::prepare_file_preview(&audio, device_rate), loop_from: None, matched_tempo })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{Arc, AtomicBool, PathBuf, Player, Prepared, Worker, WorkspacePreview, channel};

    #[test]
    fn a_canceled_workspace_preview_never_reaches_the_device() {
        let (player, mut render) = Player::callback_fixture(Arc::new(soundcraft_model::Session::default()));
        let (send, result) = channel();
        let worker =
            Worker { path: PathBuf::from("Pending.wav"), device_rate: 48_000, canceled: Arc::new(AtomicBool::new(false)), tempo: None, result };
        let mut preview = WorkspacePreview { worker: Some(worker), ..WorkspacePreview::default() };
        preview.stop(Some(&player));
        send.send(Ok(Some(Prepared { frames: vec![[0.5, -0.5]; 512], loop_from: None, matched_tempo: false }))).unwrap();
        preview.poll(Some(&player), &egui::Context::default());
        assert!(!preview.loading());
        assert!(!player.file_preview_active());
        let mut output = [1.0; 512];
        render(&mut output);
        assert!(output.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn workspace_auditions_a_declared_loop_at_its_own_tempo_and_then_on_the_session_downbeat() {
        use crate::{Services, SoundApp};
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::file_access::{AutomationRoots, confine};
        use std::time::{Duration, Instant};

        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Tempo-Audition").unwrap().canonicalize().unwrap();
        let library = fixture.join("Library");
        std::fs::create_dir(&library).unwrap();
        let loop_path = library.join("Ninety BPM.wav");
        let bed = fixture.join("Project bed.wav");
        let rate = 48_000;
        let beat_source = 32_000;
        let beat_session = 24_000;
        let loop_session = 4 * beat_session;
        let authored: Vec<f32> = (0..4 * beat_source)
            .map(|frame| {
                let phase = frame % beat_source;
                if phase < 3_360 { (phase as f32 * std::f32::consts::TAU * 440.0 / rate as f32).sin() * 0.4 } else { 0.0 }
            })
            .collect();
        let encode = |samples| {
            let audio = craft_audio::AudioBuffer { sample_rate: rate as u32, channels: vec![samples] };
            craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap()
        };
        let mut loop_bytes = encode(authored);
        let mut descriptor = [0u8; 24];
        descriptor[12..16].copy_from_slice(&4u32.to_le_bytes());
        descriptor[16..18].copy_from_slice(&4u16.to_le_bytes());
        descriptor[18..20].copy_from_slice(&4u16.to_le_bytes());
        descriptor[20..24].copy_from_slice(&90.0_f32.to_le_bytes());
        loop_bytes.extend_from_slice(b"acid");
        loop_bytes.extend_from_slice(&24u32.to_le_bytes());
        loop_bytes.extend_from_slice(&descriptor);
        let riff_size = u32::try_from(loop_bytes.len() - 8).unwrap();
        loop_bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
        std::fs::write(&loop_path, &loop_bytes).unwrap();
        std::fs::write(&bed, encode(vec![0.0625; 8 * rate])).unwrap();

        let scope = AutomationRoots::new(&[&fixture], &[]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut engine = soundcraft_engine::Engine::default();
            engine.execute("file.import_audio", &json!({"path": bed})).unwrap();
            assert!((engine.session().tempo.tempo_at_tick(0) - 120.0).abs() < 0.000_001);
            let project = engine.session_arc();
            let (player, mut render) = Player::callback_fixture(project.clone());
            let mut app = SoundApp::new(engine, Some(player), Services::default());
            app.ui.workspace_dir = library.to_str().unwrap().to_owned();
            app.run("window.workspace", json!({})).unwrap();
            let mut h =
                Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
                    |ui, app: &mut SoundApp| {
                        app.logic(&ui.ctx().clone());
                        app.ui(ui);
                    },
                    app,
                );
            let wait_for = |h: &mut Harness<'_, SoundApp>, label| {
                let deadline = Instant::now() + Duration::from_secs(10);
                while h.query_by_label(label).is_none() {
                    h.step();
                    assert!(Instant::now() < deadline, "Workspace did not display {label}");
                    std::thread::sleep(Duration::from_millis(2));
                }
            };
            wait_for(&mut h, "🔊 Ninety BPM.wav");
            h.get_by_label("🔊 Ninety BPM.wav").click_accesskit();
            h.run_steps(3);
            let play = |h: &mut Harness<'_, SoundApp>, label| {
                h.get_by_label("Play Preview").click_accesskit();
                wait_for(h, label);
            };
            let configure = |h: &mut Harness<'_, SoundApp>, option| {
                h.get_by_label("Preview Options").click_accesskit();
                wait_for(h, option);
                h.get_by_role_and_label(Role::CheckBox, option).click_accesskit();
                h.run_steps(2);
                h.key_press(egui::Key::Escape);
                h.run_steps(3);
            };
            let mut output = |frames| {
                let mut pcm = vec![0.0; frames * 2];
                for block in pcm.chunks_mut(386) {
                    render(block);
                }
                pcm
            };
            let peak =
                |pcm: &[f32], at: usize, len: usize| pcm[at * 2..(at + len) * 2].chunks_exact(2).map(|frame| frame[0].abs()).fold(0.0_f32, f32::max);

            play(&mut h, "Previewing Ninety BPM.wav");
            let original = output(4 * beat_source + 256);
            for beat in 0..4 {
                assert!(peak(&original, beat * beat_source, 3_360) > 0.15);
            }
            assert!(peak(&original, beat_session, 2_400) < 0.01);
            assert!(peak(&original, 4 * beat_source, 256) < 0.000_001);
            wait_for(&mut h, "Play Preview");
            h.run_steps(2);

            configure(&mut h, "Match Session Tempo");
            play(&mut h, "Previewing Ninety BPM.wav");
            let converted = output(loop_session + 256);
            for beat in 0..4 {
                assert!(peak(&converted, beat * beat_session, 3_360) > 0.15, "expected the converted beat at index {beat}");
            }
            let tone_energy = |frequency: f64| {
                let omega = std::f64::consts::TAU * frequency / rate as f64;
                let (sin, cos) = converted[768..4_096].chunks_exact(2).enumerate().fold((0.0, 0.0), |(sin, cos), (index, sample)| {
                    let (a, b) = (omega * index as f64).sin_cos();
                    (sin + a * f64::from(sample[0]), cos + b * f64::from(sample[0]))
                });
                sin * sin + cos * cos
            };
            assert!(tone_energy(440.0) > 10.0 * tone_energy(440.0 * 120.0 / 90.0));
            assert!(peak(&converted, beat_source, 2_400) < 0.01);
            assert!(peak(&converted, loop_session, 256) < 0.000_001);
            assert!(!h.state().engine.transport.playing);
            h.run_steps(3);

            configure(&mut h, "Loop Preview");
            let start = 12_000;
            h.state_mut().run("transport.play", json!({"from": start})).unwrap();
            h.run_steps(3);
            let warm = output(512);
            let baseline = warm[512];
            assert!(baseline > 0.0);
            play(&mut h, "Waiting for the session downbeat…");
            let delay = loop_session - start - 512;
            let synchronized = output(delay + loop_session + 256);
            assert!(synchronized[..delay * 2].chunks_exact(2).all(|frame| (frame[0] - baseline).abs() < 0.000_001));
            for (mixed, preview) in synchronized[delay * 2..(delay + loop_session) * 2].chunks_exact(2).zip(converted.chunks_exact(2)) {
                assert!((mixed[0] - baseline - preview[0]).abs() < 0.000_001, "the preview must enter on the exact session downbeat");
            }
            assert!(peak(&synchronized, delay + loop_session + 32, 224) > baseline + 0.05);
            assert!(h.state().engine.transport.playing);
            assert!(Arc::ptr_eq(&project, &h.state().engine.session_arc()));
            assert_eq!(std::fs::read(&loop_path).unwrap(), loop_bytes);
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
