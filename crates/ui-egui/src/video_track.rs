//! Video track: the movie pool (opened from `Session::videos` paths, decoded off the UI thread)
//! and thumbnails drawn along video clips in the Edit window.
//!
//! Decoding runs on one background thread on native targets: the playhead frame request always
//! replaces the previous one (latest wins), thumbnails queue behind it. On the web there are no
//! threads, so the same worker runs inline on the UI thread with a per-frame budget.

use crate::SoundApp;
use crate::edit_window::{sample_at, x_of};
use crate::theme::regular;
use egui::{Color32, Painter, Rect, pos2};
use soundcraft_model::{ClipContent, ClipId, Session, SourceId, Track};
use soundcraft_time::Samples;
use soundcraft_video::{Frame, FrameSchedule, Movie, MovieInfo, PreviewQuality, convert::ViewingSpace};
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod gpu;

/// `edit.flags` key set while the Video track is offline (Options › Video Track Online).
pub const OFFLINE_FLAG: &str = "video.offline";
/// Most thumbnail textures kept; beyond that the cache is cleared and refilled on demand.
const MAX_THUMBS: usize = 600;

/// Identity of a movie: session source id plus a hash of its path (ids repeat across sessions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MovieKey(pub SourceId, pub u64);

impl MovieKey {
    pub fn new(id: SourceId, path: &str) -> MovieKey {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut h);
        MovieKey(id, h.finish())
    }
}

/// A thumbnail request key: movie, time (ms) and pixel height.
type ThumbKey = (MovieKey, i64, u32);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PreviewOptions {
    pub raster: Option<(u32, u32)>,
    pub space: ViewingSpace,
    pub quality: PreviewQuality,
    pub accelerate: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Processing {
    Software,
    Pending,
    Accelerated(String),
    Fallback(&'static str),
}

#[derive(Clone)]
enum SelectedProcessor {
    Software,
    Unavailable(&'static str),
    #[cfg(not(target_arch = "wasm32"))]
    Gpu(Arc<gpu::Gpu>),
}

impl SelectedProcessor {
    fn attach(&self, movie: &mut Movie) {
        let converter: Option<Arc<dyn soundcraft_video::convert::PlaneConverter>> = match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Gpu(gpu) if movie.supports_preview_conversion() && !gpu.failed() => Some(gpu.clone()),
            _ => None,
        };
        movie.set_preview_converter(converter);
    }

    fn status(&self, movie: &Movie) -> Processing {
        // This is only for the native GPU branch.
        #[cfg(target_arch = "wasm32")]
        let _ = movie;
        match self {
            Self::Software => Processing::Software,
            Self::Unavailable(why) => Processing::Fallback(why),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Gpu(_) if !movie.supports_preview_conversion() => Processing::Fallback("Picture codec uses the software path"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Gpu(gpu) if gpu.failed() => Processing::Fallback("GPU picture conversion failed"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Gpu(gpu) => Processing::Accelerated(gpu.name.clone()),
        }
    }
}

struct PrimeRequest {
    token: u64,
    key: MovieKey,
    path: String,
    start: f64,
    end: f64,
    frames: u8,
    preview: PreviewOptions,
}

enum PrimeState {
    Pending(u64),
    Ready(Result<u8, String>),
}

enum Job {
    Prime(PrimeRequest),
    Frame { key: MovieKey, path: String, secs: f64, preview: PreviewOptions },
    Thumb { key: MovieKey, path: String, secs: f64, h: u32, tk: ThumbKey },
}

struct CachedMovieInfo {
    info: Result<MovieInfo, String>,
    nominal_rate: Option<(u32, u32)>,
}

enum Done {
    Primed { token: u64, preview: PreviewOptions, key: MovieKey, prepared: Result<(u8, Arc<Frame>), String> },
    Info(MovieKey, CachedMovieInfo),
    Schedule(MovieKey, FrameSchedule),
    Frame(MovieKey, PreviewOptions, Result<Arc<Frame>, String>),
    Processing(MovieKey, PreviewOptions, Processing),
    Thumb(ThumbKey, Result<Arc<Frame>, String>),
}

/// Owns the open movies; runs jobs (on the worker thread, or inline on wasm).
#[derive(Default)]
struct Worker {
    movies: HashMap<MovieKey, Result<Movie, String>>,
    schedule_sent: Option<MovieKey>,
    #[cfg(not(target_arch = "wasm32"))]
    processor: Option<SelectedProcessor>,
}

impl Worker {
    fn open(&mut self, key: MovieKey, path: &str, out: &mut Vec<Done>) -> Option<&mut Movie> {
        if !self.movies.contains_key(&key) {
            let m = open_movie(path);
            let nominal_rate = m.as_ref().ok().and_then(Movie::nominal_frame_rate);
            let info = m.as_ref().map(|m| m.info().clone()).map_err(Clone::clone);
            out.push(Done::Info(key, CachedMovieInfo { info, nominal_rate }));
            // Keep a handful of movies open.
            if self.movies.len() >= 8 {
                self.movies.clear();
            }
            self.movies.insert(key, m);
        }
        self.movies.get_mut(&key).and_then(|m| m.as_mut().ok())
    }

    fn processor(&mut self, accelerate: bool) -> SelectedProcessor {
        if !accelerate {
            #[cfg(not(target_arch = "wasm32"))]
            if matches!(self.processor.as_ref(), Some(SelectedProcessor::Unavailable(_)))
                || matches!(self.processor.as_ref(), Some(SelectedProcessor::Gpu(gpu)) if gpu.failed())
            {
                self.processor = None;
            }
            return SelectedProcessor::Software;
        }
        #[cfg(target_arch = "wasm32")]
        {
            SelectedProcessor::Unavailable("GPU picture processing is unavailable in the browser")
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.processor
                .get_or_insert_with(|| match gpu::Gpu::hardware() {
                    Ok(gpu) => SelectedProcessor::Gpu(Arc::new(gpu)),
                    Err(error) => SelectedProcessor::Unavailable(error),
                })
                .clone()
        }
    }

    fn run(&mut self, job: Job, send_schedule: impl FnOnce(Done)) -> Vec<Done> {
        let mut out = Vec::new();
        match job {
            Job::Prime(request) => {
                let PrimeRequest { token, key, path, start, end, frames, preview } = request;
                self.schedule_sent = Some(key);
                let processor = self.processor(preview.accelerate);
                let prepared = match self.open(key, &path, &mut out) {
                    Some(movie) => {
                        send_schedule(Done::Schedule(key, movie.frame_schedule()));
                        processor.attach(movie);
                        let result = prime_movie(movie, start, end, frames, preview).map_err(|error| error.to_string());
                        if result.is_ok() {
                            out.push(Done::Processing(key, preview, processor.status(movie)));
                        }
                        result
                    }
                    None => Err("movie offline".into()),
                };
                out.push(Done::Primed { token, preview, key, prepared });
            }
            Job::Frame { key, path, secs, preview } => {
                let announce = self.schedule_sent.replace(key) != Some(key) || !self.movies.contains_key(&key);
                let processor = self.processor(preview.accelerate);
                let decoded = match self.open(key, &path, &mut out) {
                    Some(m) => {
                        if announce && m.info().decodable {
                            // Make deadlines available before a slow first decode completes.
                            send_schedule(Done::Schedule(key, m.frame_schedule()));
                        }
                        let aspect = m.info().pixel_aspect;
                        processor.attach(m);
                        let result = m
                            .preview_frame_at(secs, preview.quality)
                            .and_then(|frame| present_frame(frame, aspect, preview))
                            .map_err(|error| error.to_string());
                        if result.is_ok() {
                            out.push(Done::Processing(key, preview, processor.status(m)));
                        }
                        result
                    }
                    None => Err("movie offline".to_string()),
                };
                out.push(Done::Frame(key, preview, decoded));
            }
            Job::Thumb { key, path, secs, h, tk } => {
                let r = match self.open(key, &path, &mut out) {
                    Some(m) => m.thumbnail_at(secs, h).map_err(|e| e.to_string()),
                    None => Err("movie offline".to_string()),
                };
                out.push(Done::Thumb(tk, r));
            }
        }
        out
    }
}

pub(crate) fn present_frame(mut frame: Arc<Frame>, aspect: f64, preview: PreviewOptions) -> soundcraft_video::Result<Arc<Frame>> {
    if let Some((width, height)) = preview.raster
        && ((frame.width, frame.height) != (width, height) || aspect != 1.0)
    {
        let mut rgba = vec![0; width as usize * height as usize * 4];
        frame.letterbox_into(aspect, (width, height), true, &mut rgba)?;
        frame = Arc::new(Frame { width, height, rgba, time: frame.time, index: frame.index });
    }
    if preview.space != ViewingSpace::Srgb {
        preview.space.apply(&mut Arc::make_mut(&mut frame).rgba);
    }
    Ok(frame)
}

fn prime_movie(movie: &mut Movie, start: f64, end: f64, frames: u8, preview: PreviewOptions) -> soundcraft_video::Result<(u8, Arc<Frame>)> {
    let index = movie.frame_index_at(start).ok_or(soundcraft_video::VideoError::OutOfRange)?;
    let picture = movie.preview_frame_at(start, preview.quality)?;
    let mut prepared = 1;
    for i in 1..frames {
        let next = index + usize::from(i);
        if movie.frame_time(next).is_none_or(|time| time >= end) {
            break;
        }
        movie.preview_frame(next, preview.quality)?;
        prepared += 1;
    }
    Ok((prepared, present_frame(picture, movie.info().pixel_aspect, preview)?))
}

pub(crate) const PROCESSING_COMMAND: &str = "video.processing_backend";

pub(crate) fn processing_command(app: &mut SoundApp, params: &serde_json::Value) -> Result<serde_json::Value, String> {
    if let Some(value) = params.get("accelerated") {
        let enable = value.as_bool().ok_or("Use true or false for accelerated picture processing")?;
        if enable != app.ui.video_accelerate {
            app.ui.video_accelerate = enable;
            app.recent_changed = true;
            app.video.cancel_prime();
            app.video.processing = None;
        }
    }
    let accelerated = app.ui.video_accelerate;
    let (backend, detail) = match app.video.processing(accelerated) {
        Processing::Software => ("software", None),
        Processing::Pending => ("pending", None),
        Processing::Accelerated(name) => ("gpu", Some(name)),
        Processing::Fallback(error) => ("software_fallback", Some(error.to_owned())),
    };
    Ok(serde_json::json!({"accelerated": accelerated, "backend": backend, "detail": detail}))
}

pub(crate) fn open_movie(path: &str) -> Result<Movie, String> {
    // The last check before the file system: the path came from a session file, so the read
    // roots apply, and only a regular file is opened (a pipe would hold the video worker
    // forever).
    soundcraft_engine::file_access::check_read(path)?;
    if !std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?.is_file() {
        return Err(format!("{path}: not a regular file"));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
        Movie::open_source(Arc::new(f)).map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        Movie::open(bytes).map_err(|e| e.to_string())
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod backend {
    use super::{Done, Job, Worker};
    use std::collections::VecDeque;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Condvar, Mutex};

    #[derive(Default)]
    struct Queue {
        frame: Option<Job>,
        thumbs: VecDeque<Job>,
        quit: bool,
    }

    /// The decoding thread and its job queue.
    pub struct Backend {
        shared: Arc<(Mutex<Queue>, Condvar)>,
        rx: Receiver<Done>,
    }

    impl Backend {
        pub fn new(ctx: egui::Context) -> Option<Backend> {
            let shared = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
            let (tx, rx) = channel();
            let s2 = Arc::clone(&shared);
            std::thread::Builder::new().name("video-decode".into()).spawn(move || run(&s2, &tx, &ctx)).ok()?;
            Some(Backend { shared, rx })
        }

        pub fn submit(&mut self, job: Job) {
            let (lock, cv) = &*self.shared;
            if let Ok(mut q) = lock.lock() {
                match job {
                    Job::Frame { .. } | Job::Prime(_) => q.frame = Some(job),
                    Job::Thumb { .. } => {
                        q.thumbs.push_back(job);
                        // Stale requests (scrolled away) are dropped; their slots are freed so
                        // they can be asked again.
                        while q.thumbs.len() > 96 {
                            q.thumbs.pop_front();
                        }
                    }
                }
                cv.notify_one();
            }
        }

        /// Finished jobs.
        pub fn poll(&mut self) -> Vec<Done> {
            self.rx.try_iter().collect()
        }

        /// Thumbnail jobs still waiting (pending slots not listed here were dropped or are running).
        pub fn queued_thumbs(&self) -> Vec<super::ThumbKey> {
            let (lock, _) = &*self.shared;
            lock.lock()
                .map(|q| q.thumbs.iter().filter_map(|j| if let Job::Thumb { tk, .. } = j { Some(*tk) } else { None }).collect())
                .unwrap_or_default()
        }
    }

    impl Drop for Backend {
        fn drop(&mut self) {
            let (lock, cv) = &*self.shared;
            if let Ok(mut q) = lock.lock() {
                q.quit = true;
            }
            cv.notify_all();
        }
    }

    fn run(shared: &(Mutex<Queue>, Condvar), tx: &Sender<Done>, ctx: &egui::Context) {
        let mut worker = Worker::default();
        loop {
            let job = {
                let (lock, cv) = shared;
                let Ok(mut q) = lock.lock() else { return };
                while q.frame.is_none() && q.thumbs.is_empty() && !q.quit {
                    q = match cv.wait(q) {
                        Ok(q) => q,
                        Err(_) => return,
                    };
                }
                if q.quit {
                    return;
                }
                match q.frame.take() {
                    Some(j) => j,
                    None => match q.thumbs.pop_back() {
                        // Newest first: what is on screen now.
                        Some(j) => j,
                        None => continue,
                    },
                }
            };
            // A decoder bug must not take the app down: contain it to this job.
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker.run(job, |d| {
                    if tx.send(d).is_ok() {
                        ctx.request_repaint();
                    }
                })
            }));
            match done {
                Ok(done) => {
                    for d in done {
                        if tx.send(d).is_err() {
                            return;
                        }
                    }
                }
                Err(_) => worker = Worker::default(),
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod backend {
    use super::{Done, Job, Worker};
    use std::collections::VecDeque;

    /// Inline decoding with a per-frame budget (no threads on the web).
    pub struct Backend {
        worker: Worker,
        frame: Option<Job>,
        thumbs: VecDeque<Job>,
        ctx: egui::Context,
    }

    impl Backend {
        pub fn new(ctx: egui::Context) -> Option<Backend> {
            Some(Backend { worker: Worker::default(), frame: None, thumbs: VecDeque::new(), ctx })
        }
        pub fn submit(&mut self, job: Job) {
            match job {
                Job::Frame { .. } | Job::Prime(_) => self.frame = Some(job),
                Job::Thumb { .. } => {
                    self.thumbs.push_back(job);
                    while self.thumbs.len() > 96 {
                        self.thumbs.pop_front();
                    }
                }
            }
        }
        /// Run at most one frame and two thumbnails per UI frame.
        pub fn poll(&mut self) -> Vec<Done> {
            let mut out = Vec::new();
            if let Some(j) = self.frame.take() {
                let done = self.worker.run(j, |schedule| out.push(schedule));
                out.extend(done);
            }
            for _ in 0..2 {
                let Some(j) = self.thumbs.pop_back() else { break };
                out.extend(self.worker.run(j, |_| {}));
            }
            if !self.thumbs.is_empty() {
                self.ctx.request_repaint();
            }
            out
        }
        pub fn queued_thumbs(&self) -> Vec<super::ThumbKey> {
            self.thumbs.iter().filter_map(|j| if let Job::Thumb { tk, .. } = j { Some(*tk) } else { None }).collect()
        }
    }
}

enum Slot {
    /// Requested at this UI time (seconds).
    Pending(f64),
    Ready(egui::TextureHandle),
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PresentationTarget {
    key: MovieKey,
    clip: ClipId,
    start: Samples,
    end: Samples,
    offset: Samples,
    sync: f64,
    sample_rate: f64,
    pull: soundcraft_engine::cmd::PicturePull,
}

impl PresentationTarget {
    pub fn secs_at(&self, at: Samples) -> f64 {
        self.pull.source_seconds(at.saturating_sub(self.start), self.offset, self.sync, self.sample_rate)
    }
}

struct PresentationSpan {
    target: PresentationTarget,
    schedule: Option<FrameSchedule>,
    // Keep the first position until the movie index comes back from the worker.
    from: Samples,
    presented: Option<usize>,
}

impl PresentationSpan {
    fn advance(&mut self, to: Samples) -> u64 {
        let Some(schedule) = &self.schedule else { return 0 };
        let first = schedule.expired_at(self.target.secs_at(self.from));
        let next = schedule.expired_at(self.target.secs_at(to));
        if next <= first {
            return 0;
        }
        self.from = to;
        let showed_one = self.presented.take().is_some_and(|index| (first..next).contains(&index));
        (next - first - usize::from(showed_one)) as u64
    }
}

/// The UI's movie cache: decoded pictures as textures (never serialised; rebuilt from paths).
#[derive(Default)]
pub struct VideoPool {
    backend: Option<backend::Backend>,
    backend_failed: bool,
    infos: HashMap<MovieKey, CachedMovieInfo>,
    thumbs: HashMap<ThumbKey, Slot>,
    /// The latest playhead picture: movie, its frame index, texture.
    current: Option<(MovieKey, usize, egui::TextureHandle)>,
    current_err: Option<(MovieKey, String)>,
    processing: Option<(MovieKey, PreviewOptions, Processing)>,
    /// Last frame request (to avoid re-sending identical requests).
    last_req: Option<(MovieKey, i64, PreviewOptions)>,
    prime_sequence: u64,
    prime: Option<PrimeState>,
    #[cfg(test)]
    prime_fixture: Option<Option<PrimeRequest>>,
    /// Pictures shown in the Video window since start (diagnostics).
    pub frames_shown: u64,
    missed_frames: u64,
    latest_schedule: Option<(MovieKey, FrameSchedule)>,
    presentation_span: Option<PresentationSpan>,
    last_presentation_position: Option<Samples>,
}

impl VideoPool {
    fn backend(&mut self, ctx: &egui::Context) -> Option<&mut backend::Backend> {
        if self.backend.is_none() && !self.backend_failed {
            self.backend = backend::Backend::new(ctx.clone());
            self.backend_failed = self.backend.is_none();
        }
        self.backend.as_mut()
    }

    /// Collect finished work (call once per frame before drawing).
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(b) = self.backend.as_mut() else { return };
        let done = b.poll();
        let queued: std::collections::HashSet<ThumbKey> = b.queued_thumbs().into_iter().collect();
        for d in done {
            self.apply_done(ctx, d);
        }
        // Pending slots whose job fell off the queue (scrolled away) may be asked for again; the
        // one being decoded right now is not queued either, so give it a moment.
        let now = ctx.input(|i| i.time);
        self.thumbs.retain(|k, s| !matches!(s, Slot::Pending(t) if now - *t > 2.0 && !queued.contains(k)));
    }

    fn apply_done(&mut self, ctx: &egui::Context, done: Done) {
        match done {
            Done::Primed { token, preview, key, prepared } => {
                if matches!(self.prime, Some(PrimeState::Pending(active)) if active == token) {
                    self.prime = None;
                    let result = prepared.map(|(count, frame)| {
                        self.apply_done(ctx, Done::Frame(key, preview, Ok(frame)));
                        count
                    });
                    self.prime = Some(PrimeState::Ready(result));
                }
            }
            Done::Info(k, info) => {
                self.infos.insert(k, info);
            }
            Done::Schedule(k, schedule) => {
                if let Some(span) = self.presentation_span.as_mut().filter(|span| span.target.key == k && span.schedule.is_none()) {
                    span.schedule = Some(schedule.clone());
                }
                self.latest_schedule = Some((k, schedule));
            }
            Done::Processing(key, preview, processing) => {
                if self.last_req.is_none_or(|(last_key, _, requested)| last_key == key && requested == preview) {
                    self.processing = Some((key, preview, processing));
                }
            }
            Done::Frame(_, _, _) if matches!(self.prime, Some(PrimeState::Pending(_))) => {}
            Done::Frame(_, preview, _) if self.last_req.is_some_and(|(_, _, requested)| requested != preview) => {}
            Done::Frame(k, _, r) => match r {
                Ok(f) => {
                    let img = color_image(&f);
                    match &mut self.current {
                        Some((ck, ci, tex)) => {
                            tex.set(img, egui::TextureOptions::LINEAR);
                            *ck = k;
                            *ci = f.index;
                        }
                        None => self.current = Some((k, f.index, ctx.load_texture("video-frame", img, egui::TextureOptions::LINEAR))),
                    }
                    self.current_err = None;
                    self.frames_shown += 1;
                }
                Err(e) => self.current_err = Some((k, e)),
            },
            Done::Thumb(tk, r) => {
                let slot = match r {
                    Ok(f) => Slot::Ready(ctx.load_texture(format!("video-thumb-{tk:?}"), color_image(&f), egui::TextureOptions::LINEAR)),
                    Err(_) => Slot::Failed,
                };
                self.thumbs.insert(tk, slot);
            }
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn deliver_test_frame(&mut self, ctx: &egui::Context, key: MovieKey, path: &str, secs: f64) {
        self.deliver_test_frame_at_raster(ctx, key, path, secs, None);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn deliver_test_frame_at_raster(&mut self, ctx: &egui::Context, key: MovieKey, path: &str, secs: f64, raster: Option<(u32, u32)>) {
        let _ = self.deliver_test_preview(ctx, key, path, secs, PreviewOptions { raster, ..Default::default() });
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn deliver_test_preview(
        &mut self,
        ctx: &egui::Context,
        key: MovieKey,
        path: &str,
        secs: f64,
        preview: PreviewOptions,
    ) -> Option<Arc<Frame>> {
        // The harness controls when a real decoded frame can reach the texture, with no thread race.
        self.backend_failed = true;
        let done = Worker::default().run(Job::Frame { key, path: path.to_owned(), secs, preview }, |schedule| self.apply_done(ctx, schedule));
        let mut picture = None;
        for done in done {
            if let Done::Frame(_, _, Ok(frame)) = &done {
                picture = Some(Arc::clone(frame));
            }
            self.apply_done(ctx, done);
        }
        picture
    }

    pub(crate) fn processing(&self, accelerate: bool) -> Processing {
        if !accelerate {
            return Processing::Software;
        }
        if let Some((key, preview, processing)) = &self.processing
            && preview.accelerate
            && self.last_req.is_none_or(|(requested_key, _, _)| *key == requested_key)
        {
            return processing.clone();
        }
        Processing::Pending
    }

    pub fn info(&self, key: MovieKey) -> Option<&Result<MovieInfo, String>> {
        self.infos.get(&key).map(|movie| &movie.info)
    }

    pub(crate) fn nominal_frame_rate(&self, key: MovieKey) -> Option<(u32, u32)> {
        self.infos.get(&key)?.nominal_rate
    }

    pub(crate) fn missed_frames(&self) -> u64 {
        self.missed_frames
    }

    pub(crate) fn reset_presentation(&mut self) {
        self.missed_frames = 0;
        self.break_presentation_span();
    }

    pub(crate) fn break_presentation_span(&mut self) {
        self.presentation_span = None;
        self.last_presentation_position = None;
    }

    /// Count deadlines reached before Stop or a loop wrap, then start a new span.
    pub(crate) fn finish_presentation_span(&mut self, end: Samples) {
        if self.last_presentation_position.is_some_and(|at| end >= at)
            && let Some(span) = &mut self.presentation_span
        {
            self.missed_frames = self.missed_frames.saturating_add(span.advance(end.min(span.target.end)));
        }
        self.break_presentation_span();
    }

    /// Count expired source-frame intervals before painting the current picture. A decoded picture
    /// that arrived too late can't retroactively satisfy its deadline.
    pub(crate) fn advance_presentation(&mut self, at: Samples, target: Option<PresentationTarget>) {
        let previous_at = self.last_presentation_position.replace(at).filter(|&prev| prev <= at);
        let span = self.presentation_span.take();
        let same_span = previous_at.is_some() && span.as_ref().is_some_and(|span| Some(span.target) == target);
        let mut start = previous_at.unwrap_or(at);
        let mut span = if same_span {
            span
        } else {
            if let Some(mut old) = span {
                if previous_at.is_some() && at >= old.target.end {
                    let end = old.target.end;
                    start = start.max(end);
                    self.missed_frames = self.missed_frames.saturating_add(old.advance(end));
                } else {
                    start = at;
                }
            }
            target.map(|target| PresentationSpan {
                target,
                schedule: self.latest_schedule.as_ref().filter(|(key, _)| *key == target.key).map(|(_, schedule)| schedule.clone()),
                from: start.max(target.start),
                presented: None,
            })
        };
        if let Some(span) = &mut span {
            self.missed_frames = self.missed_frames.saturating_add(span.advance(at));
        }
        self.presentation_span = span;
    }

    /// Mark only a matching texture painted during its own presentation interval.
    pub(crate) fn mark_presented(&mut self, at: Samples) {
        if let Some(span) = &mut self.presentation_span
            && let Some((key, index, _)) = &self.current
            && *key == span.target.key
            && span.schedule.as_ref().and_then(|s| s.frame_at(span.target.secs_at(at))) == Some(*index)
        {
            span.presented = Some(*index);
        }
    }

    pub(crate) fn begin_prime(&mut self, ctx: &egui::Context, picture: &Picture<'_>, start: f64, frames: u8, preview: PreviewOptions) -> bool {
        let Ok(path) = picture.path else { return false };
        self.prime_sequence = self.prime_sequence.wrapping_add(1);
        let token = self.prime_sequence;
        let request =
            PrimeRequest { token, key: picture.key, path: path.to_owned(), start, end: picture.target.secs_at(picture.target.end), frames, preview };
        self.last_req = None;
        self.current = None;
        self.current_err = None;
        self.prime = Some(PrimeState::Pending(token));
        #[cfg(test)]
        if let Some(fixture) = &mut self.prime_fixture {
            *fixture = Some(request);
            return true;
        }
        let Some(backend) = self.backend(ctx) else {
            self.prime = None;
            return false;
        };
        backend.submit(Job::Prime(request));
        true
    }

    pub(crate) fn is_priming(&self) -> bool {
        self.prime.is_some()
    }

    pub(crate) fn take_prime(&mut self) -> Option<Result<u8, String>> {
        if matches!(self.prime, Some(PrimeState::Ready(_)))
            && let Some(PrimeState::Ready(result)) = self.prime.take()
        {
            Some(result)
        } else {
            None
        }
    }

    pub(crate) fn cancel_prime(&mut self) {
        self.prime = None;
        #[cfg(test)]
        if let Some(fixture) = &mut self.prime_fixture {
            *fixture = None;
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn hold_prime_for_test(&mut self) {
        self.prime_fixture = Some(None);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn deliver_prime_for_test(&mut self, ctx: &egui::Context) -> (u8, usize, f64) {
        let request = self.prime_fixture.as_mut().and_then(Option::take).expect("picture prime is queued");
        let output = Worker::default().run(Job::Prime(request), |schedule| self.apply_done(ctx, schedule));
        let result = output
            .iter()
            .find_map(|done| {
                if let Done::Primed { prepared: Ok((frames, picture)), .. } = done { Some((*frames, picture.index, picture.time)) } else { None }
            })
            .expect("the generated clip could not be primed");
        for done in output {
            self.apply_done(ctx, done);
        }
        result
    }

    /// Ask for the picture at `secs` of the movie (the Video window).
    pub(crate) fn request_frame(&mut self, ctx: &egui::Context, key: MovieKey, path: &str, secs: f64, fps: f64, preview: PreviewOptions) {
        if self.prime.is_some() {
            return;
        }
        let q = (secs * fps.max(1.0) * 4.0).floor() as i64;
        if self.last_req == Some((key, q, preview)) {
            return;
        }
        if self.last_req.is_some_and(|(_, _, old)| old != preview) {
            self.processing = None;
            self.current = None;
            self.current_err = None;
        }
        self.last_req = Some((key, q, preview));
        let path = path.to_string();
        if let Some(b) = self.backend(ctx) {
            b.submit(Job::Frame { key, path, secs, preview });
        }
    }

    /// The current playhead picture for `key`, if one has been decoded.
    pub fn current(&self, key: MovieKey) -> Option<&egui::TextureHandle> {
        self.current.as_ref().filter(|c| c.0 == key).map(|c| &c.2)
    }

    /// Frame index of the decoded picture currently available to the Video window.
    pub fn current_frame(&self, key: MovieKey) -> Option<usize> {
        self.current.as_ref().filter(|c| c.0 == key).map(|c| c.1)
    }

    pub fn current_error(&self, key: MovieKey) -> Option<&str> {
        self.current_err.as_ref().filter(|c| c.0 == key).map(|c| c.1.as_str())
    }

    /// A thumbnail at `secs`, `h` pixels high; requested in the background when missing.
    pub fn thumb(&mut self, ctx: &egui::Context, key: MovieKey, path: &str, secs: f64, h: u32) -> Option<egui::TextureHandle> {
        let tk = (key, (secs * 1000.0).round() as i64, h);
        match self.thumbs.get(&tk) {
            Some(Slot::Ready(t)) => return Some(t.clone()),
            Some(Slot::Pending(_) | Slot::Failed) => return None,
            None => {}
        }
        if self.thumbs.len() >= MAX_THUMBS {
            self.thumbs.retain(|_, s| matches!(s, Slot::Pending(_)));
        }
        self.thumbs.insert(tk, Slot::Pending(ctx.input(|i| i.time)));
        let path = path.to_string();
        if let Some(b) = self.backend(ctx) {
            b.submit(Job::Thumb { key, path, secs, h, tk });
        }
        None
    }
}

fn color_image(f: &Frame) -> egui::ColorImage {
    let (w, h) = (f.width as usize, f.height as usize);
    if f.rgba.len() == w * h * 4 {
        egui::ColorImage::from_rgba_unmultiplied([w, h], &f.rgba)
    } else {
        egui::ColorImage::new([1, 1], vec![Color32::BLACK])
    }
}

/// True unless Options › Video Track Online is off.
pub fn online(s: &Session) -> bool {
    !s.edit.flag(OFFLINE_FLAG)
}

/// Movie time (seconds) shown at timeline position `at` by a video clip, including the session's
/// Video Sync Offset (positive delays the picture).
pub fn movie_secs(s: &Session, clip_start: Samples, offset: Samples, at: Samples) -> f64 {
    soundcraft_engine::cmd::picture_pull(s).source_seconds(
        at.saturating_sub(clip_start),
        offset,
        video_sync_offset(s),
        s.sample_rate.as_f64().max(1.0),
    )
}

fn video_sync_offset(s: &Session) -> f64 {
    let sync = s.edit.value("video.sync_offset", 0.0);
    if sync.is_finite() { sync } else { 0.0 }
}

pub(crate) struct Picture<'a> {
    pub key: MovieKey,
    pub path: Result<&'a str, &'a str>,
    pub fps: f64,
    pub target: PresentationTarget,
}

/// The picture at `at`: use the chosen track or the topmost active Video track with an unmuted clip.
/// The path is the movie's, or why it is offline.
pub(crate) fn picture_at(s: &Session, at: Samples) -> Option<Picture<'_>> {
    let main = soundcraft_engine::cmd::main_video_track(s);
    for t in s.tracks.iter().filter(|t| t.kind == soundcraft_model::TrackKind::Video && !t.inactive && main.is_none_or(|id| t.id == id)) {
        for c in t.clips() {
            if c.muted || !c.range().contains(at) {
                continue;
            }
            if let ClipContent::Video { source, offset } = c.content
                && let Some(v) = s.video(source)
            {
                let key = MovieKey::new(source, &v.path);
                let path = v.offline.as_deref().map_or(Ok(v.path.as_str()), Err);
                let target = PresentationTarget {
                    key,
                    clip: c.id,
                    start: c.start,
                    end: c.end(),
                    offset,
                    sync: video_sync_offset(s),
                    sample_rate: s.sample_rate.as_f64().max(1.0),
                    pull: soundcraft_engine::cmd::picture_pull(s),
                };
                return Some(Picture { key, path, fps: v.frame_rate, target });
            }
        }
    }
    None
}

/// Draw thumbnails inside the video clips of `track` (called from the Edit window's track row,
/// after the clip blocks are painted).
pub fn draw_lane(app: &mut SoundApp, painter: &Painter, s: &Session, track: &Track, tl: Rect, lane: Rect) {
    if !track.clips().iter().any(|c| c.is_video()) {
        return;
    }
    let ctx = painter.ctx().clone();
    let blocks = track.view == "blocks";
    if !blocks {
        app.video.poll(&ctx);
    }
    let on = online(s);
    let ppp = ctx.pixels_per_point();
    for clip in track.clips() {
        let ClipContent::Video { source, offset } = clip.content else { continue };
        'thumbs: {
            if blocks {
                break 'thumbs;
            }
            let x0 = x_of(s, tl, clip.start);
            let x1 = x_of(s, tl, clip.end()).max(x0 + 1.0);
            let body = Rect::from_min_max(pos2(x0 + 1.0, lane.min.y + 2.0), pos2(x1 - 1.0, lane.max.y - 2.0));
            let vis = body.intersect(lane);
            if vis.width() < 2.0 || vis.height() < 6.0 {
                break 'thumbs;
            }
            let p = painter.with_clip_rect(vis);
            let Some(v) = s.video(source) else {
                p.text(
                    vis.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::localization::text("movie missing from session"),
                    regular(10.0),
                    Color32::from_rgb(220, 120, 120),
                );
                break 'thumbs;
            };
            if !on {
                p.text(
                    vis.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::localization::text("Video Track Offline"),
                    regular(10.0),
                    Color32::from_gray(170),
                );
                break 'thumbs;
            }
            if let Some(why) = &v.offline {
                p.text(
                    vis.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::localized_format!("media offline: {why}", why = crate::localization::text(why)),
                    regular(10.0),
                    Color32::from_rgb(220, 120, 120),
                );
                break 'thumbs;
            }
            let key = MovieKey::new(source, &v.path);
            if let Some(Err(e)) = app.video.info(key) {
                p.text(
                    vis.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::localized_format!("media offline: {e}", e = crate::localization::text(e)),
                    regular(10.0),
                    Color32::from_rgb(220, 120, 120),
                );
                break 'thumbs;
            }
            let aspect = app.video.info(key).and_then(|i| i.as_ref().ok()).map_or(v.aspect(), MovieInfo::display_aspect) as f32;
            let th = body.height();
            let tw = (th * aspect).clamp(8.0, 600.0);
            // Pixel height bucket (multiples of 16) so zooming the track does not re-decode constantly.
            let hpx = (((th * ppp) / 16.0).ceil() * 16.0).clamp(16.0, 256.0) as u32;
            let first = ((vis.min.x - body.min.x) / tw).floor().max(0.0) as i64;
            let mut k = first;
            loop {
                let tx = body.min.x + k as f32 * tw;
                if tx > vis.max.x || k > first + 400 {
                    break;
                }
                let at = sample_at(s, tl, tx);
                let secs = movie_secs(s, clip.start, offset, at.max(clip.start));
                let r = Rect::from_min_max(pos2(tx, body.min.y), pos2((tx + tw).min(body.max.x), body.max.y));
                match app.video.thumb(&ctx, key, &v.path, secs.max(0.0), hpx) {
                    Some(tex) => {
                        let full = Rect::from_min_size(r.min, egui::vec2(tw, th));
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2((r.width() / tw).clamp(0.0, 1.0), 1.0));
                        p.image(tex.id(), Rect::from_min_max(full.min, pos2(r.max.x, full.max.y)), uv, Color32::WHITE);
                    }
                    None => {
                        p.rect_filled(r.shrink(1.0), 0.0, Color32::from_rgb(24, 24, 26));
                    }
                }
                p.line_segment([pos2(tx, body.min.y), pos2(tx, body.max.y)], egui::Stroke::new(1.0, Color32::from_black_alpha(160)));
                k += 1;
            }
        }
        // The name pill goes over the thumbnails.
        crate::edit_window::draw_clip_labels(painter, s, tl, lane, clip, None);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{Done, Slot, draw_lane, open_movie, picture_at};
    use egui::{Rect, pos2, vec2};
    use serde_json::json;

    fn preview_comparison(processor: Option<super::SelectedProcessor>, expected_status: &str) {
        use super::{Job, MovieKey, PreviewOptions, Worker};
        use soundcraft_model::SourceId;
        use soundcraft_video::{Frame, PreviewQuality};
        use std::sync::Arc;
        let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-picture-processing").unwrap();
        let path = dir.join("animated.mp4");
        let movie = soundcraft_video::synth::h264_mp4_with(5, 3, 5, 3, 24, &|i, x, y| {
            [(16 + 31 * i + 3 * x + 4 * y) as u8, (81 + 19 * x) as u8, (129 + 22 * y) as u8]
        })
        .unwrap();
        std::fs::write(&path, movie).unwrap();
        let path = path.to_str().unwrap();
        let key = MovieKey::new(SourceId(7), path);
        let mut worker = Worker::default();
        let ctx = egui::Context::default();
        let mut app = crate::SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let frame = |app: &mut crate::SoundApp, worker: &mut Worker, time: f64, preview: PreviewOptions| -> Arc<Frame> {
            let output = worker.run(Job::Frame { key, path: path.to_owned(), secs: time, preview }, |_| {});
            let mut result = None;
            for msg in output {
                if let Done::Frame(_, _, Ok(frame)) = &msg {
                    result = Some(Arc::clone(frame));
                }
                app.video.apply_done(&ctx, msg);
            }
            result.expect("preview must remain usable")
        };
        let set = |app: &mut crate::SoundApp, accelerated| app.run(super::PROCESSING_COMMAND, json!({"accelerated":accelerated})).unwrap();
        let status = |app: &mut crate::SoundApp| app.run(super::PROCESSING_COMMAND, json!({})).unwrap();
        for quality in [PreviewQuality::Full, PreviewQuality::Draft] {
            // Seek backwards and then forward again. Switching modes must not substitute
            // an old cached RGBA frame or change the selected timeline picture.
            for (time, index) in [(0.152, 3), (0.042, 1), (0.169, 4)] {
                let preview = PreviewOptions { quality, ..Default::default() };
                set(&mut app, false);
                let software = frame(&mut app, &mut worker, time, preview);
                assert_eq!(software.index, index);
                assert!((software.time - index as f64 / 24.).abs() < 1e-9);
                assert_eq!(status(&mut app)["backend"], "software");

                set(&mut app, true);
                worker.processor.clone_from(&processor);
                let selected = frame(&mut app, &mut worker, time, PreviewOptions { accelerate: true, ..preview });
                assert_eq!(status(&mut app)["backend"], expected_status);
                assert_eq!(*selected, *software, "all pixels, frame index and timestamp must match");
                if expected_status == "software_fallback" {
                    assert!(status(&mut app)["detail"].as_str().is_some_and(|why| !why.is_empty()));
                }
                assert!(app.video.current(key).is_some());
            }
        }
        let prefs = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(prefs["video_accelerate"], true);
        assert!(serde_json::from_value::<crate::UiState>(prefs).unwrap().video_accelerate);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unavailable_picture_gpu_reports_software_fallback_and_keeps_frames() {
        preview_comparison(Some(super::SelectedProcessor::Unavailable("No compatible picture GPU is available")), "software_fallback");
    }

    #[test]
    #[ignore = "needs a Vulkan CPU adapter (Lavapipe); exercises the shader but is not GPU verification"]
    fn picture_compute_shader_matches_the_reference_on_vulkan_cpu() {
        let gpu = super::gpu::Gpu::software_test_adapter().expect("install a Vulkan CPU adapter");
        preview_comparison(Some(super::SelectedProcessor::Gpu(std::sync::Arc::new(gpu))), "gpu");
    }

    #[test]
    #[ignore = "run with only a Vulkan CPU driver visible, such as Lavapipe"]
    fn software_only_vulkan_discovery_keeps_the_software_backend() {
        assert!(super::gpu::Gpu::software_test_adapter().is_ok());
        preview_comparison(None, "software_fallback");
    }

    #[test]
    #[ignore = "requires an actual compatible GPU; run on a supported Linux workstation"]
    fn hardware_picture_processing_matches_the_reference() {
        let gpu = super::gpu::Gpu::hardware().expect("the hardware check requires a physical or virtual GPU, not a CPU adapter");
        preview_comparison(Some(super::SelectedProcessor::Gpu(std::sync::Arc::new(gpu))), "gpu");
    }

    #[test]
    fn only_a_regular_movie_file_is_opened() {
        let dir = std::env::temp_dir().join(format!("soundcraft-open-movie-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (folder, missing, junk, movie) = (dir.to_string_lossy().to_string(), dir.join("none.mp4"), dir.join("junk.mp4"), dir.join("a.mp4"));
        assert!(open_movie(&folder).err().unwrap_or_default().contains("not a regular file"));
        assert!(open_movie(&missing.to_string_lossy()).is_err());
        std::fs::write(&junk, b"not a movie").unwrap();
        let err = open_movie(&junk.to_string_lossy()).err().unwrap_or_default();
        assert!(!err.is_empty() && !err.contains("not a regular file"), "{err}");
        std::fs::write(&movie, soundcraft_video::synth::h264_mp4(2, 2).unwrap()).unwrap();
        assert!(open_movie(&movie.to_string_lossy()).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_to_video_blocks_hides_cached_thumbnails_without_changing_the_picture_edit() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = Fixture(std::env::temp_dir().join(format!("sc-video-lane-{}.mov", std::process::id())));
        std::fs::write(&file.0, soundcraft_video::synth::mjpeg_mov(4).unwrap()).unwrap();
        let path = file.0.to_str().unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path": path})).unwrap();
        let track = engine.session().tracks[0].id;
        let clips = engine.session().tracks[0].clips().to_vec();
        let key = picture_at(engine.session(), 0).unwrap().key;
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx, true);
        app.video.backend_failed = true;
        let lane = Rect::from_min_size(pos2(20.0, 30.0), vec2(800.0, 80.0));
        let paint_lane = |app: &mut crate::SoundApp| {
            let mut output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 240.0))), ..Default::default() },
                |ui| {
                    let s = app.engine.session_arc();
                    draw_lane(app, ui.painter(), &s, s.track(track).unwrap(), lane, lane);
                },
            );
            // Inspect the paint meshes without uploading textures to a display backend.
            output.textures_delta.clear();
            ctx.tessellate(output.shapes, output.pixels_per_point)
        };
        // Fill a request from the real lane at the time and pixel height it needs.
        paint_lane(&mut app);
        let thumb = *app.video.thumbs.keys().min_by_key(|t| t.1).unwrap();
        let frame = open_movie(path).unwrap().thumbnail_at(thumb.1 as f64 / 1000.0, thumb.2);
        app.video.apply_done(&ctx, Done::Thumb(thumb, frame.map_err(|err| err.to_string())));
        let Some(Slot::Ready(texture)) = app.video.thumbs.get(&thumb) else { panic!("thumbnail texture missing") };
        let texture = texture.id();
        let lane_draws_thumbnail = |app: &mut crate::SoundApp| {
            paint_lane(app).iter().any(|p| matches!(&p.primitive, egui::epaint::Primitive::Mesh(m) if m.texture_id == texture))
        };

        assert!(lane_draws_thumbnail(&mut app));
        app.run("track.view", json!({"track": track, "view": "blocks"})).unwrap();
        assert!(!lane_draws_thumbnail(&mut app));
        assert_eq!(app.engine.session().track(track).unwrap().clips(), clips);
        assert_eq!(picture_at(app.engine.session(), 0).unwrap().key, key);
        app.run("track.view", json!({"track": track, "view": "waveform"})).unwrap();
        assert!(lane_draws_thumbnail(&mut app));
    }
}
