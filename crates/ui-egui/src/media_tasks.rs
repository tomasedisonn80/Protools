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
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};

mod priority;
pub(crate) use priority::{IndexPriority, IndexWait};

const MAX_TASKS: usize = 32;

#[derive(Default)]
pub(crate) struct MediaTasks {
    groups: VecDeque<CopyGroup>,
    next_id: u64,
    notice: Option<String>,
    index_priority: IndexPriority,
    deferring_playback: bool,
    #[cfg(test)]
    progress_observer: Option<ProgressObserver>,
}

#[cfg(test)]
type ProgressObserver = Arc<dyn Fn(MediaCopyProgress) + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyKind {
    File,
    Batch,
    Priority,
}

struct CopyGroup {
    id: u64,
    kind: CopyKind,
    files: Vec<CopyTask>,
}

struct CopyTask {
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
        self.progress.set_mode(CopyMode::Canceling);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum CopyMode {
    #[default]
    Copying,
    Pausing,
    Paused,
    PausingForPlayback,
    DeferredForPlayback,
    ResumeQueued,
    Canceling,
}

impl CopyMode {
    fn occupies_worker_slot(self) -> bool {
        matches!(self, Self::Copying | Self::Pausing | Self::PausingForPlayback | Self::Canceling)
    }
}

#[derive(Default)]
struct Progress {
    mode: Mutex<CopyMode>,
    wake: Condvar,
    bytes: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    fn lock(&self) -> MutexGuard<'_, CopyMode> {
        self.mode.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mode(&self) -> CopyMode {
        *self.lock()
    }

    fn set_mode(&self, mode: CopyMode) {
        *self.lock() = mode;
        self.wake.notify_one();
    }

    fn defer_playback(&self, defer: bool) {
        let mut mode = self.lock();
        match (*mode, defer) {
            (CopyMode::Copying, true) => *mode = CopyMode::PausingForPlayback,
            (CopyMode::PausingForPlayback, false) => *mode = CopyMode::Copying,
            (CopyMode::DeferredForPlayback, false) => *mode = CopyMode::ResumeQueued,
            _ => {}
        }
    }

    fn checkpoint(&self, ctx: &egui::Context) -> bool {
        let mut mode = self.lock();
        let paused = match *mode {
            CopyMode::Pausing => Some(CopyMode::Paused),
            CopyMode::PausingForPlayback => Some(CopyMode::DeferredForPlayback),
            _ => None,
        };
        if let Some(paused) = paused {
            *mode = paused;
            drop(mode);
            ctx.request_repaint();
            mode = self.lock();
        }
        let mode = self
            .wake
            .wait_while(mode, |mode| matches!(mode, CopyMode::Paused | CopyMode::DeferredForPlayback | CopyMode::ResumeQueued))
            .unwrap_or_else(PoisonError::into_inner);
        *mode != CopyMode::Canceling
    }
}

impl MediaTasks {
    pub(crate) fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    fn files(&self) -> impl Iterator<Item = &CopyTask> {
        self.groups.iter().flat_map(|group| &group.files)
    }

    pub(crate) fn update(&mut self, ctx: &egui::Context, defer_playback: bool) {
        self.deferring_playback = defer_playback;
        for task in self.groups.iter_mut().flat_map(|group| &mut group.files) {
            task.finish();
            if let State::Running(running) = &task.state {
                running.progress.defer_playback(defer_playback);
            }
        }
        self.update_index_priority();
        if defer_playback || self.files().any(CopyTask::occupies_worker_slot) {
            return;
        }
        let next = self
            .groups
            .iter()
            .position(|group| group.kind == CopyKind::Priority && group.ready())
            .or_else(|| self.groups.iter().position(CopyGroup::ready));
        if let Some(task) = next.and_then(|index| self.groups.get_mut(index)).and_then(|group| group.files.iter_mut().find(|task| task.ready())) {
            if let State::Running(running) = &task.state {
                running.progress.set_mode(CopyMode::Copying);
                return;
            }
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

    pub(crate) fn index_priority(&self) -> &IndexPriority {
        &self.index_priority
    }

    fn update_index_priority(&self) {
        let priority =
            self.groups.iter().filter(|group| group.kind == CopyKind::Priority).flat_map(|group| &group.files).any(CopyTask::blocks_indexing);
        let reason = if self.deferring_playback { Some(IndexWait::Playback) } else { priority.then_some(IndexWait::PriorityCopy) };
        self.index_priority.set_reason(reason);
    }

    pub(crate) fn toolbar_status(&self, bouncing: bool) -> &'static str {
        if self.files().any(|task| matches!(task.state, State::Failed(_))) {
            text("Task failed")
        } else if bouncing || self.files().any(CopyTask::pending) {
            text("Tasks active")
        } else {
            text("Tasks idle")
        }
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui, services: &Services) {
        self.add_controls(ui, services);
        if self.deferring_playback && self.files().any(CopyTask::pending) {
            live(ui, text("Media work waiting for playback to stop"));
        }
        if let Some(notice) = &self.notice {
            live(ui, notice);
        }
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for group in &mut self.groups {
                ui.push_id(group.id, |ui| group.show(ui));
            }
        });
    }

    fn add_controls(&mut self, ui: &mut egui::Ui, services: &Services) {
        let Some(pick_folder) = &services.pick_folder else { return };
        ui.horizontal_wrapped(|ui| {
            if let Some(pick) = &services.pick_open {
                let choices = [(CopyKind::File, "Queue Media Copy…"), (CopyKind::Priority, "Queue Priority Copy…")];
                for (kind, label) in choices {
                    if ui.button(text(label)).clicked()
                        && let Some(source) = pick("file.import_audio", craft_audio::DECODE_EXTENSIONS)
                    {
                        self.choose_destination(ui.ctx(), vec![source], pick_folder.as_ref(), kind);
                    }
                }
            }
            if let Some(pick_many) = &services.pick_open_many
                && ui.button(text("Queue Media Batch…")).clicked()
            {
                self.choose_destination(ui.ctx(), pick_many("file.import_audio"), pick_folder.as_ref(), CopyKind::Batch);
            }
        });
    }

    fn choose_destination(&mut self, ctx: &egui::Context, sources: Vec<PathBuf>, pick_folder: &dyn Fn(&Path) -> Option<PathBuf>, kind: CopyKind) {
        let Some(source) = sources.first() else { return };
        let occupied: usize = self.groups.iter().filter(|group| group.pending()).map(|group| group.files.len()).sum();
        if sources.len() > MAX_TASKS.saturating_sub(occupied) {
            self.notice = Some(crate::localized_format!(
                "The media queue can hold up to {limit} files. Wait for copies to finish or choose fewer files.",
                limit = MAX_TASKS
            ));
            return;
        }
        let Some(folder) = pick_folder(source.parent().unwrap_or(Path::new("."))) else { return };
        let mut total = self.files().count() + sources.len();
        while total > MAX_TASKS {
            let Some(oldest) = self.groups.iter().position(|group| !group.pending()) else { return };
            if let Some(removed) = self.groups.remove(oldest) {
                total -= removed.files.len();
            }
        }
        self.notice = None;
        self.next_id += 1;
        let roots = file_access::current();
        let files = sources.into_iter().map(|source| CopyTask { source, folder: folder.clone(), state: State::Queued(roots.clone()) }).collect();
        self.groups.push_back(CopyGroup { id: self.next_id, kind, files });
        self.update_index_priority();
        ctx.request_repaint();
    }
}

impl CopyGroup {
    fn pending(&self) -> bool {
        self.files.iter().any(CopyTask::pending)
    }

    fn ready(&self) -> bool {
        self.files.iter().any(CopyTask::ready)
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        if self.kind == CopyKind::Batch {
            ui.separator();
            let id = self.id;
            let progress = self.files.iter().map(CopyTask::fraction).sum::<f32>() / self.files.len() as f32;
            let copied = self.files.iter().filter(|file| matches!(file.state, State::Completed(_))).count();
            let failed = self.files.iter().filter(|file| matches!(file.state, State::Failed(_))).count();
            let canceled = self.files.iter().filter(|file| matches!(file.state, State::Canceled)).count();
            ui.add(egui::ProgressBar::new(progress).show_percentage()).accessible_name(crate::localized_format!("Copy batch {id} progress", id = id));
            live(
                ui,
                &crate::localized_format!(
                    "{copied} copied · {failed} failed · {canceled} canceled",
                    copied = copied,
                    failed = failed,
                    canceled = canceled
                ),
            );
            ui.collapsing(crate::localized_format!("Copy batch {id}", id = id), |ui| {
                for (index, task) in self.files.iter_mut().enumerate() {
                    ui.push_id(index, |ui| task.show(ui, false));
                }
            });
        } else if let Some(task) = self.files.first_mut() {
            task.show(ui, self.kind == CopyKind::Priority);
        }
    }
}

impl CopyTask {
    fn pending(&self) -> bool {
        matches!(self.state, State::Queued(_) | State::Running(_))
    }

    fn fraction(&self) -> f32 {
        match &self.state {
            State::Queued(_) => 0.0,
            State::Running(run) => copy_fraction(&run.progress),
            State::Completed(_) | State::Canceled | State::Failed(_) => 1.0,
        }
    }

    fn blocks_indexing(&self) -> bool {
        match &self.state {
            State::Queued(_) => true,
            State::Running(running) => running.progress.mode() != CopyMode::Paused,
            _ => false,
        }
    }

    fn occupies_worker_slot(&self) -> bool {
        matches!(&self.state, State::Running(running) if running.progress.mode().occupies_worker_slot())
    }

    fn ready(&self) -> bool {
        match &self.state {
            State::Queued(_) => true,
            State::Running(running) => running.progress.mode() == CopyMode::ResumeQueued,
            _ => false,
        }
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
                    background.checkpoint(&ctx)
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

    fn finish(&mut self) {
        let State::Running(running) = &self.state else { return };
        self.state = match running.done.try_recv() {
            Ok(Ok(Some(path))) => State::Completed(path),
            Ok(Ok(None)) => State::Canceled,
            Ok(Err(error)) => State::Failed(error),
            Err(TryRecvError::Disconnected) => State::Failed(text("The media copy stopped before it reported a result.").into()),
            Err(TryRecvError::Empty) => return,
        };
    }

    fn show(&mut self, ui: &mut egui::Ui, priority: bool) {
        let source = self.source.file_name().unwrap_or_default().to_string_lossy();
        let label = if priority {
            crate::localized_format!("Priority copy {source}", source = source)
        } else {
            crate::localized_format!("Copy {source}", source = source)
        };
        ui.separator();
        ui.label(label).on_hover_text(self.source.to_string_lossy());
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
    let mode = progress.mode();
    show_copy_progress(ui, progress, mode);
    ui.horizontal(|ui| {
        if mode == CopyMode::Copying && ui.button(text("Pause Copy")).clicked() {
            progress.set_mode(CopyMode::Pausing);
        }
        if mode == CopyMode::Paused && ui.button(text("Resume Copy")).clicked() {
            progress.set_mode(CopyMode::ResumeQueued);
            ui.ctx().request_repaint();
        }
        if ui.add_enabled(mode != CopyMode::Canceling, egui::Button::new(text("Cancel Copy"))).clicked() {
            progress.set_mode(CopyMode::Canceling);
        }
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}

fn copy_fraction(progress: &Progress) -> f32 {
    let total = progress.total.load(Ordering::Relaxed);
    let bytes = progress.bytes.load(Ordering::Relaxed).min(total);
    bytes as f32 / total.max(1) as f32
}

fn show_copy_progress(ui: &mut egui::Ui, progress: &Progress, mode: CopyMode) {
    let status = match mode {
        CopyMode::Copying => "Copying media…",
        CopyMode::Pausing => "Pausing copy…",
        CopyMode::Paused => "Copy paused",
        CopyMode::PausingForPlayback => "Pausing copy for playback…",
        CopyMode::DeferredForPlayback => "Copy deferred during playback",
        CopyMode::ResumeQueued => "Copy waiting to resume",
        CopyMode::Canceling => "Canceling copy…",
    };
    live(ui, text(status));
    let total = progress.total.load(Ordering::Relaxed);
    let bytes = progress.bytes.load(Ordering::Relaxed).min(total);
    if total > 0 {
        let status = crate::localized_format!("{bytes} of {total} bytes", bytes = bytes, total = total);
        ui.add(egui::ProgressBar::new(bytes as f32 / total as f32).text(status)).accessible_name(text("Copy progress"));
    }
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

    #[test]
    fn task_manager_pauses_one_copy_allows_another_to_finish_and_resumes_the_same_output() {
        use super::State;
        use std::sync::atomic::AtomicU64;

        let (folder, source, target) = fixture();
        let original = std::fs::read(&source).unwrap();
        let independent = folder.join("Independent Take.wav");
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![-0.5; 96]] };
        let other = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&independent, &other).unwrap();
        let scope = AutomationRoots::new(&[&folder], &[&target]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(vec![source.clone(), independent.clone()], &target);
            let project = h.state().engine.session_arc();
            let recorded = Arc::new(AtomicU64::new(0));
            let observed = Arc::clone(&recorded);
            let (release, checkpoint) = channel();
            let checkpoint = Mutex::new(checkpoint);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0
                    && progress.bytes < progress.total
                    && observed.compare_exchange(0, progress.bytes, Ordering::Relaxed, Ordering::Relaxed).is_ok()
                {
                    checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                }
            }));
            h.run_steps(3);
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy progress");
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy Independent Take.wav");
            h.get_by_label("Copy queued");
            h.get_by_label("Pause Copy").click_accesskit();
            wait_for(&mut h, "Pausing copy…");
            release.send(()).unwrap();

            wait_for(&mut h, "Copy paused");
            let finished_other = target.join(independent.file_name().unwrap());
            wait_for(&mut h, finished_other.to_str().unwrap());
            let first = target.join(source.file_name().unwrap());
            assert!(!first.exists());
            let offset = recorded.load(Ordering::Relaxed);
            assert!(offset > 0 && offset < original.len() as u64);
            let State::Running(paused) = &h.state().media_tasks.groups.front().unwrap().files.first().unwrap().state else {
                panic!("first copy should still be paused")
            };
            assert_eq!(paused.progress.bytes.load(Ordering::Relaxed), offset);

            h.get_by_label("Resume Copy").click_accesskit();
            wait_for(&mut h, first.to_str().unwrap());
            assert_eq!(std::fs::read(&first).unwrap(), original);
            assert_eq!(std::fs::read(&finished_other).unwrap(), other);
            assert_eq!(std::fs::read(&source).unwrap(), original);
            assert_eq!(std::fs::read(&independent).unwrap(), other);
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 2);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn edit_toolbar_reports_idle_active_and_failed_copies_and_opens_their_task_manager() {
        let (folder, source, target) = fixture();
        let original = std::fs::read(&source).unwrap();
        let scope = AutomationRoots::new(&[&folder], &[&target]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(vec![source.clone()], &target);
            let project = h.state().engine.session_arc();
            h.state_mut().run("window.task_manager", json!({})).unwrap();
            h.run_steps(3);
            h.get_by_label("Tasks idle").click_accesskit();
            wait_for(&mut h, "Queue Media Copy…");
            let first = AtomicBool::new(true);
            let (release, checkpoint) = channel();
            let checkpoint = Mutex::new(checkpoint);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0 && first.swap(false, Ordering::Relaxed) {
                    checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                }
            }));
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy progress");
            h.state_mut().run("window.task_manager", json!({})).unwrap();
            h.run_steps(3);
            h.get_by_label("Tasks active");
            assert!(!h.state().ui.show_task_manager && h.query_by_label("Copy progress").is_none());

            let moved = folder.join("Moved Room Tone.wav");
            std::fs::rename(&source, &moved).unwrap();
            release.send(()).unwrap();
            wait_for(&mut h, "Task failed");
            assert!(!h.state().ui.show_task_manager && h.query_by_label("Copy failed").is_none());

            h.get_by_label("Task failed").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            wait_for(&mut h, "Copy failed");
            h.get_by_label("Copy Room Tone.wav");
            h.get_by_label("Copy Failure Details").click_accesskit();
            let error = format!("{}: {}", source.display(), std::fs::metadata(&source).unwrap_err());
            wait_for(&mut h, &error);
            assert_eq!(std::fs::read(&moved).unwrap(), original);
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn task_manager_groups_two_media_batches_with_live_progress_and_distinct_file_results() {
        let (folder, source, target) = fixture();
        let original = std::fs::read(&source).unwrap();
        let missing = folder.join("Missing Batch Take.wav");
        std::fs::copy(&source, &missing).unwrap();
        let second = [("Batch Two A.wav", -0.25), ("Batch Two B.wav", 0.375)].map(|(name, value)| {
            let path = folder.join(name);
            let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![value; 96]] };
            let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            (path, bytes)
        });

        let scope = AutomationRoots::new(&[&folder], &[&target]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(Vec::new(), &target);
            let batches =
                std::cell::RefCell::new([vec![source.clone(), missing.clone()], second.iter().map(|(path, _)| path.clone()).collect()].into_iter());
            h.state_mut().services.pick_open_many = Some(Box::new(move |_| batches.borrow_mut().next().unwrap_or_default()));
            let project = h.state().engine.session_arc();
            let first = AtomicBool::new(true);
            let (release, checkpoint) = channel();
            let checkpoint = Mutex::new(checkpoint);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0 && progress.bytes < progress.total && first.swap(false, Ordering::Relaxed) {
                    checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(15)).unwrap();
                }
            }));
            h.run_steps(3);
            h.get_by_label("Queue Media Batch…").click_accesskit();
            wait_for(&mut h, "Copy batch 1");
            h.run_steps(3);
            h.get_by_label("Queue Media Batch…").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            assert_eq!(h.state().media_tasks.groups.len(), 2);
            wait_for(&mut h, "Copy batch 2");
            assert!(h.query_by_label("Copy Room Tone.wav").is_none());
            h.get_by_label("Copy batch 1").click_accesskit();
            wait_for(&mut h, "Copy Room Tone.wav");
            h.get_by_label("Copy Missing Batch Take.wav");
            h.get_by_label("Copy queued");
            let progress = |h: &Harness<'_, SoundApp>| h.get_by_label("Copy batch 1 progress").accesskit_node().numeric_value().unwrap();
            let until = Instant::now() + Duration::from_secs(8);
            while progress(&h) == 0.0 {
                h.step();
                assert!(Instant::now() < until, "no partial batch progress");
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(h.get_by_label("Copy batch 2 progress").accesskit_node().numeric_value(), Some(0.0));

            std::fs::remove_file(&missing).unwrap();
            release.send(()).unwrap();
            wait_for(&mut h, "1 copied · 1 failed · 0 canceled");
            h.get_by_label("Copy complete");
            h.get_by_label("Copy failed");
            h.get_by_label("Copy batch 1").click_accesskit();
            wait_for(&mut h, "2 copied · 0 failed · 0 canceled");
            assert!(h.query_by_label("Copy Batch Two A.wav").is_none());

            assert_eq!(std::fs::read(target.join(source.file_name().unwrap())).unwrap(), original);
            assert_eq!(std::fs::read(&source).unwrap(), original);
            for (path, bytes) in &second {
                assert_eq!(&std::fs::read(target.join(path.file_name().unwrap())).unwrap(), bytes);
                assert_eq!(&std::fs::read(path).unwrap(), bytes);
            }
            assert!(!target.join(missing.file_name().unwrap()).exists());
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 3);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn workspace_priority_copy_finishes_before_the_running_index_resumes_and_publishes() {
        use std::sync::atomic::AtomicUsize;

        let (folder, source, target) = fixture();
        let original = std::fs::read(&source).unwrap();
        let library = folder.join("Indexed Library");
        let cache = folder.join("Index Cache");
        for directory in [&library, &cache] {
            std::fs::create_dir(directory).unwrap();
        }
        let count = 29;
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 96]] };
        let indexed_pcm = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        for index in 0..count {
            std::fs::write(library.join(format!("Index Take {index:02}.wav")), &indexed_pcm).unwrap();
        }
        let scope = AutomationRoots::new(&[&folder], &[&target, &cache]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(vec![source.clone()], &target);
            let project = h.state().engine.session_arc();
            let checked = Arc::new(AtomicUsize::new(0));
            let watched = Arc::clone(&checked);
            let (release_index, index_checkpoint) = channel();
            let index_checkpoint = Mutex::new(index_checkpoint);
            h.state().media_tasks.index_priority().observe(move || {
                if watched.fetch_add(1, Ordering::Relaxed) == 11 {
                    index_checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                }
            });
            let first = AtomicBool::new(true);
            let (release_copy, copy_checkpoint) = channel();
            let copy_checkpoint = Mutex::new(copy_checkpoint);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0 && progress.bytes < progress.total && first.swap(false, Ordering::Relaxed) {
                    copy_checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                }
            }));

            h.state_mut().run("window.task_manager", json!({})).unwrap();
            h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
            h.state_mut().services.workspace_metadata_index = Some(cache.clone());
            h.state_mut().run("window.workspace", json!({})).unwrap();
            h.run_steps(3);
            h.get_by_label("Update Media Index").click_accesskit();
            wait_for(&mut h, "Indexing audio metadata…");
            let until = Instant::now() + Duration::from_secs(8);
            while checked.load(Ordering::Relaxed) < 12 {
                assert!(Instant::now() < until, "recursive indexing never reached its checkpoint");
                std::thread::sleep(Duration::from_millis(2));
            }

            h.state_mut().run("window.task_manager", json!({})).unwrap();
            h.run_steps(3);
            h.get_by_label("Queue Priority Copy…").click_accesskit();
            wait_for(&mut h, "Priority copy Room Tone.wav");
            wait_for(&mut h, "Copy progress");
            release_index.send(()).unwrap();
            wait_for(&mut h, "Index paused for priority copy");
            let before_release = checked.load(Ordering::Relaxed);
            assert_eq!(before_release, 12);
            assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
            let copied = target.join(source.file_name().unwrap());
            assert!(!copied.exists());

            release_copy.send(()).unwrap();
            wait_for(&mut h, "Copy complete");
            assert_eq!(std::fs::read(&copied).unwrap(), original);
            wait_for(&mut h, &format!("{count} indexed · {count} read · 0 reused · 0 removed"));
            assert!(checked.load(Ordering::Relaxed) > before_release);

            h.get_by_label("Update Media Index").click_accesskit();
            wait_for(&mut h, &format!("{count} indexed · 0 read · {count} reused · 0 removed"));
            assert_eq!(std::fs::read(&source).unwrap(), original);
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 1);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn task_manager_defers_a_running_copy_and_pending_media_during_session_playback_then_resumes_on_stop() {
        let (folder, source, target) = fixture();
        let original = std::fs::read(&source).unwrap();
        let later = folder.join("After Playback.wav");
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![-0.375; 96]] };
        let later_pcm = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&later, &later_pcm).unwrap();

        let scope = AutomationRoots::new(&[&folder], &[&target]).unwrap().unwrap();
        confine(Some(&scope), || {
            let mut h = harness(vec![source.clone(), later.clone()], &target);
            h.state_mut().engine.execute("file.import_audio", &json!({"path": source})).unwrap();
            let project = h.state().engine.session_arc();
            let (player, mut render) = soundcraft_playback::Player::callback_fixture(project.clone());
            h.state_mut().player = Some(player);
            let first = AtomicBool::new(true);
            let (release, checkpoint) = channel();
            let checkpoint = Mutex::new(checkpoint);
            h.state_mut().media_tasks.progress_observer = Some(Arc::new(move |progress| {
                if progress.bytes > 0 && progress.bytes < progress.total && first.swap(false, Ordering::Relaxed) {
                    checkpoint.lock().unwrap().recv_timeout(Duration::from_secs(15)).unwrap();
                }
            }));

            h.run_steps(3);
            h.get_by_label("Defer media work during playback").click_accesskit();
            h.run_steps(3);
            assert!(h.state().ui.defer_media_during_playback);
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy progress");
            h.get_by_label("Queue Media Copy…").click_accesskit();
            wait_for(&mut h, "Copy After Playback.wav");
            h.get_by_label("Copy queued");

            h.state_mut().run("transport.play", json!({"from": 0})).unwrap();
            wait_for(&mut h, "Pausing copy for playback…");
            let mut output = [0.0; 1024];
            render(&mut output);
            assert!(h.state().engine.transport.playing);
            assert!(output.iter().any(|sample| sample.abs() > 0.05));

            release.send(()).unwrap();
            wait_for(&mut h, "Copy deferred during playback");
            h.get_by_label("Media work waiting for playback to stop");
            let first = target.join(source.file_name().unwrap());
            let second = target.join(later.file_name().unwrap());
            assert!(!first.exists() && !second.exists());

            h.state_mut().run("transport.stop", json!({})).unwrap();
            wait_for(&mut h, first.to_str().unwrap());
            wait_for(&mut h, second.to_str().unwrap());
            assert!(!h.state().engine.transport.playing);
            assert_eq!(std::fs::read(&first).unwrap(), original);
            assert_eq!(std::fs::read(&second).unwrap(), later_pcm);
            assert_eq!(std::fs::read(&source).unwrap(), original);
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 2);
            assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }
}
