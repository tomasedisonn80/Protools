//! Driver and controls for the desktop media copy queue.
use crate::{
    Services,
    import::with_launch_access,
    localization::{error_text, text},
};
use soundcraft_engine::{
    file_access::{self, AutomationRoots},
    io::{MediaCopyProgress, copy_media_file},
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};

const MAX_TASKS: usize = 32;

#[derive(Default)]
pub(crate) struct MediaTasks {
    tasks: VecDeque<CopyTask>,
    next_id: u64,
    #[cfg(test)]
    progress_observer: Option<ProgressObserver>,
}

#[cfg(test)]
type ProgressObserver = Arc<dyn Fn(MediaCopyProgress) + Send + Sync>;

struct CopyTask {
    id: u64,
    source: PathBuf,
    folder: PathBuf,
    state: State,
}

enum State {
    Queued(Option<Arc<AutomationRoots>>),
    Running(Running),
    Completed(PathBuf),
    Canceled,
    Failed(String),
}

struct Running {
    progress: Arc<Progress>,
    done: Receiver<Result<Option<PathBuf>, String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    bytes: AtomicU64,
    total: AtomicU64,
}

impl MediaTasks {
    pub(crate) fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub(crate) fn update(&mut self, ctx: &egui::Context) {
        if let Some(task) = self.tasks.iter_mut().find(|task| matches!(task.state, State::Running(_)))
            && !task.finish()
        {
            return;
        }
        if let Some(task) = self.tasks.iter_mut().find(|task| matches!(task.state, State::Queued(_))) {
            #[cfg(test)]
            let observe = self.progress_observer.clone();
            let observe = move |value: MediaCopyProgress| {
                #[cfg(test)]
                if let Some(observe) = &observe {
                    observe(value);
                }
                #[cfg(not(test))]
                let _ = value;
            };
            task.start(ctx, observe);
        }
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui, services: &Services) {
        self.add_control(ui, services);
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for task in &mut self.tasks {
                ui.push_id(task.id, |ui| task.show(ui));
            }
        });
    }

    fn add_control(&mut self, ui: &mut egui::Ui, services: &Services) {
        let (Some(pick_open), Some(pick_folder)) = (&services.pick_open, &services.pick_folder) else { return };
        let full = self.tasks.len() >= MAX_TASKS && self.tasks.iter().all(CopyTask::pending);
        if !ui.add_enabled(!full, egui::Button::new(text("Queue Media Copy…"))).clicked() {
            return;
        }
        let Some(source) = pick_open("file.import_audio", craft_audio::DECODE_EXTENSIONS) else { return };
        let Some(folder) = pick_folder(source.parent().unwrap_or(std::path::Path::new("."))) else { return };
        if self.tasks.len() >= MAX_TASKS
            && let Some(oldest) = self.tasks.iter().position(|task| !task.pending())
        {
            self.tasks.remove(oldest);
        }
        self.next_id += 1;
        self.tasks.push_back(CopyTask { id: self.next_id, source, folder, state: State::Queued(file_access::current()) });
        ui.ctx().request_repaint();
    }
}

impl CopyTask {
    fn pending(&self) -> bool {
        matches!(self.state, State::Queued(_) | State::Running(_))
    }

    fn start(&mut self, ctx: &egui::Context, observe: impl Fn(MediaCopyProgress) + Send + 'static) {
        let State::Queued(roots) = &mut self.state else { return };
        let roots = roots.take();
        let progress = Arc::new(Progress::default());
        let background = Arc::clone(&progress);
        let source = self.source.clone();
        let folder = self.folder.clone();
        let ctx = ctx.clone();
        let (send, done) = channel();
        let worker = std::thread::Builder::new().name("media-copy".into()).spawn(move || {
            let result = with_launch_access(roots.as_ref(), || {
                copy_media_file(&source, &folder, |progress| {
                    background.total.store(progress.total, Ordering::Relaxed);
                    background.bytes.store(progress.bytes, Ordering::Relaxed);
                    observe(progress);
                    !background.cancel.load(Ordering::Relaxed)
                })
                .map_err(|error| error.to_string())
            });
            let _ = send.send(result);
            ctx.request_repaint();
        });
        self.state = match worker {
            Ok(_) => State::Running(Running { progress, done }),
            Err(error) => State::Failed(crate::localized_format!("Could not start the copy: {}", error)),
        };
    }

    fn finish(&mut self) -> bool {
        let State::Running(running) = &self.state else { return true };
        self.state = match running.done.try_recv() {
            Ok(Ok(Some(path))) => State::Completed(path),
            Ok(Ok(None)) => State::Canceled,
            Ok(Err(error)) => State::Failed(error),
            Err(TryRecvError::Disconnected) => State::Failed(text("The media copy stopped before it reported a result.").into()),
            Err(TryRecvError::Empty) => return false,
        };
        true
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let source = self.source.file_name().unwrap_or_default().to_string_lossy();
        ui.separator();
        ui.label(crate::localized_format!("Copy {source}", source = source)).on_hover_text(self.source.to_string_lossy());
        ui.label(self.folder.to_string_lossy());
        match &self.state {
            State::Queued(_) => {
                live(ui, text("Copy queued"));
                if ui.button(text("Cancel Copy")).clicked() {
                    self.state = State::Canceled;
                }
            }
            State::Running(running) => show_running(ui, running),
            State::Completed(path) => {
                live(ui, text("Copy complete"));
                ui.label(path.to_string_lossy());
            }
            State::Canceled => live(ui, text("Copy canceled")),
            State::Failed(reason) => {
                live(ui, text("Copy failed"));
                ui.collapsing(text("Copy Failure Details"), |ui| {
                    ui.label(error_text(reason));
                    ui.label(text("Reconnect missing storage or choose the new location before queuing another copy."));
                });
            }
        }
    }
}

fn show_running(ui: &mut egui::Ui, running: &Running) {
    let progress = &running.progress;
    let canceled = progress.cancel.load(Ordering::Relaxed);
    live(ui, if canceled { text("Canceling copy…") } else { text("Copying media…") });
    let total = progress.total.load(Ordering::Relaxed);
    let bytes = progress.bytes.load(Ordering::Relaxed).min(total);
    if total > 0 {
        let status = crate::localized_format!("{bytes} of {total} bytes", bytes = bytes, total = total);
        ui.add(egui::ProgressBar::new(bytes as f32 / total as f32).text(status)).accessible_name(text("Copy progress"));
    }
    if ui.add_enabled(!canceled, egui::Button::new(text("Cancel Copy"))).clicked() {
        progress.cancel.store(true, Ordering::Relaxed);
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}

fn live(ui: &mut egui::Ui, label: &str) {
    let response = ui.label(label);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

#[cfg(test)]
mod tests {
    use super::{Arc, Ordering, channel};
    use crate::{Services, SoundApp};
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use serde_json::json;
    use soundcraft_engine::{
        Engine,
        file_access::{AutomationRoots, confine},
    };
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, atomic::AtomicBool};
    use std::time::{Duration, Instant};

    fn fixture() -> (PathBuf, PathBuf, PathBuf) {
        let folder =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Media-Task").unwrap().canonicalize().unwrap();
        let source = folder.join("Room Tone.wav");
        let target = folder.join("Copies");
        std::fs::create_dir(&target).unwrap();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 192_000]] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&source, bytes).unwrap();
        (folder, source, target)
    }

    fn harness(picks: Vec<PathBuf>, target: &Path) -> Harness<'static, SoundApp> {
        let picks = std::cell::RefCell::new(picks.into_iter());
        let target = target.to_owned();
        let services = Services {
            pick_open: Some(Box::new(move |_, _| picks.borrow_mut().next())),
            pick_folder: Some(Box::new(move |_| Some(target.clone()))),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.run("window.task_manager", json!({})).unwrap();
        Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 850.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    }

    fn wait_for(h: &mut Harness<'_, SoundApp>, expected: &str) {
        let end = Instant::now() + Duration::from_secs(8);
        while h.query_by_label(expected).is_none() {
            h.step();
            assert!(Instant::now() < end, "Task Manager did not display {expected}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn task_manager_shows_real_media_copy_progress_and_cancels_without_publishing_partial_output() {
        let (folder, source, target) = fixture();
        let original = std::fs::read(&source).unwrap();
        let scope = AutomationRoots::new(&[&folder], &[&target]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(vec![source.clone()], &target);
            let project = h.state().engine.session_arc();
            let reached = Arc::new(AtomicBool::new(false));
            let visible = Arc::clone(&reached);
            let (release, checkpoint) = channel();
            let checkpoint = Mutex::new(checkpoint);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0 && progress.bytes < progress.total && !visible.swap(true, Ordering::Relaxed) {
                    checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                }
            }));
            h.run_steps(3);
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy progress");
            h.get_by_label("Copy Room Tone.wav");
            let end = Instant::now() + Duration::from_secs(8);
            while !reached.load(Ordering::Relaxed) {
                assert!(Instant::now() < end, "no bytes were copied");
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(!target.join("Room Tone.wav").exists());
            h.get_by_label("Cancel Copy").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            wait_for(&mut h, "Canceling copy…");
            release.send(()).unwrap();
            wait_for(&mut h, "Copy canceled");
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
            assert_eq!(std::fs::read(&source).unwrap(), original);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn task_manager_retains_the_missing_source_reason_while_an_unrelated_media_copy_completes() {
        let (folder, source, target) = fixture();
        let missing = folder.join("Missing Take.wav");
        let unrelated = folder.join("Unrelated Take.wav");
        std::fs::copy(&source, &missing).unwrap();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![-0.375; 96]] };
        let expected = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&unrelated, &expected).unwrap();

        let scope = AutomationRoots::new(&[&folder], &[&target]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(vec![source.clone(), missing.clone(), unrelated.clone()], &target);
            let project = h.state().engine.session_arc();
            let (release, checkpoint) = channel();
            let checkpoint = Mutex::new(checkpoint);
            let first = AtomicBool::new(true);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0 && first.swap(false, Ordering::Relaxed) {
                    checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                }
            }));
            h.run_steps(3);
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy progress");
            for (index, name) in ["Copy Missing Take.wav", "Copy Unrelated Take.wav"].into_iter().enumerate() {
                h.get_by_label("Queue Media Copy…").click_accesskit();
                wait_for(&mut h, name);
                assert_eq!(h.query_all_by_label("Copy queued").count(), index + 1);
            }
            std::fs::remove_file(&missing).unwrap();
            let error = format!("{}: {}", missing.display(), std::fs::metadata(&missing).unwrap_err());
            release.send(()).unwrap();
            let copied = target.join(unrelated.file_name().unwrap());
            wait_for(&mut h, copied.to_str().unwrap());
            h.get_by_label("Copy failed");

            h.state_mut().run("window.task_manager", json!({})).unwrap();
            h.run_steps(3);
            assert!(h.query_by_label("Copy failed").is_none());
            h.state_mut().run("window.task_manager", json!({})).unwrap();
            wait_for(&mut h, "Copy failed");
            h.get_by_label("Copy Failure Details").click_accesskit();
            wait_for(&mut h, &error);
            h.get_by_label("Reconnect missing storage or choose the new location before queuing another copy.");
            assert!(!target.join(missing.file_name().unwrap()).exists());
            assert_eq!(std::fs::read(&copied).unwrap(), expected);
            assert_eq!(std::fs::read(&unrelated).unwrap(), expected);
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 2);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }
}
