//! Import Audio reads and decodes on a worker thread, so the app keeps drawing and stays usable
//! while a long file loads (issue #597). When the audio is ready it is handed to the engine
//! (`Engine::offer_import`) and `file.import_audio` runs as before, now only placing the clip:
//! undo, the journal, the CLI, MCP and the control channel see the same command, and calls from
//! the control channel still run synchronously.

use crate::SoundApp;
use serde_json::{Value, json};
use soundcraft_engine::{
    PendingAudioImport,
    file_access::{self, AutomationRoots},
};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct ImportLaunch {
    pub document: u64,
    pub roots: Option<Arc<AutomationRoots>>,
}

/// Work deferred to a different frame or thread keeps the authority at launch.
pub(crate) fn with_launch_access<T>(roots: Option<&Arc<AutomationRoots>>, run: impl FnOnce() -> T) -> T {
    match roots {
        Some(roots) => file_access::confine(Some(roots), run),
        None => file_access::unconfined(run),
    }
}

struct Request {
    params: Value,
    launch: ImportLaunch,
    bounced: bool,
    resumed: bool,
}

impl Request {
    fn belongs_to(&self, app: &SoundApp) -> bool {
        self.belongs_to_document(app.doc_epoch)
    }

    fn belongs_to_document(&self, document: u64) -> bool {
        self.launch.document == document
    }

    fn pending(&self) -> PendingAudioImport {
        PendingAudioImport { params: self.params.clone(), bounced: self.bounced }
    }
}

fn failure(bounced: bool, error: String) -> String {
    if bounced { crate::localized_format!("Bounce saved, but audio import failed: {error}", error = error) } else { error }
}

/// Imports waiting and the one decoding now. One file decodes at a time: each can take gigabytes.
#[derive(Default)]
pub struct Imports {
    queue: VecDeque<Request>,
    held: Vec<PendingAudioImport>,
    #[cfg(not(target_arch = "wasm32"))]
    running: Option<Running>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Running {
    request: Request,
    name: String,
    /// The session rate the audio is decoded for.
    rate: u32,
    rx: std::sync::mpsc::Receiver<Result<soundcraft_engine::io::DecodedImport, String>>,
}

impl Imports {
    /// Whether a file is decoding or waiting.
    pub fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.running.is_some() {
            return true;
        }
        !self.queue.is_empty()
    }

    fn requests(&self, document: u64) -> impl Iterator<Item = &Request> {
        #[cfg(not(target_arch = "wasm32"))]
        let running = self.running.iter().map(|running| &running.request);
        #[cfg(target_arch = "wasm32")]
        let running = std::iter::empty::<&Request>();
        running.chain(&self.queue).filter(move |request| request.belongs_to_document(document))
    }

    pub(crate) fn pending(&self, document: u64) -> Vec<PendingAudioImport> {
        self.requests(document).map(Request::pending).chain(self.held.iter().cloned()).collect()
    }

    pub(crate) fn show_tasks(&self, ui: &mut egui::Ui, document: u64) -> bool {
        let mut jobs = self.requests(document).map(|request| &request.params).chain(self.held.iter().map(|held| &held.params)).peekable();
        if jobs.peek().is_none() {
            return false;
        }
        ui.heading(crate::localization::text("Audio Imports"));
        egui::ScrollArea::vertical().id_salt("pending-imports").max_height(112.0).show(ui, |ui| {
            for params in jobs {
                if let Some(filename) = params["path"].as_str().and_then(|path| Path::new(path).file_name()) {
                    ui.label(filename.to_string_lossy());
                }
            }
        });
        if !self.held.is_empty() {
            ui.label(crate::localization::text("Some saved audio imports could not resume. Reopen the session when the files are available."));
        }
        true
    }

    /// The file decoding now and how many wait after it.
    fn label(&self) -> Option<(String, usize)> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(r) = &self.running {
            return Some((r.name.clone(), self.queue.len()));
        }
        None
    }
}

/// Imports the audio file `params["path"]` names (the `file.import_audio` params) in the
/// background; several `paths` queue one import each. Anything else (no path, the browser) runs the command now.
pub fn start(app: &mut SoundApp, mut params: Value) {
    if app.ui.convert_imported_wav_to_bwf
        && params.get("preserve_native").and_then(Value::as_bool) != Some(true)
        && let Some(fields) = params.as_object_mut()
    {
        fields.entry("convert_to_bwf").or_insert(json!(true));
    }
    // Several picked files: one queue entry each, so they decode one at a time and the app stays responsive.
    if !cfg!(target_arch = "wasm32")
        && params.get("path").is_none()
        && let Some(paths) = params.get("paths").and_then(Value::as_array)
    {
        let singles: Vec<Value> = paths
            .iter()
            .filter_map(Value::as_str)
            .map(|p| {
                let mut one = params.clone();
                if let Some(o) = one.as_object_mut() {
                    o.remove("paths");
                    o.insert("path".into(), Value::from(p));
                }
                one
            })
            .collect();
        if !singles.is_empty() {
            for params in singles {
                if let Some(request) = import_request(app, params) {
                    app.imports.queue.push_back(request);
                }
            }
            return;
        }
    }
    let Some(request) = import_request(app, params) else { return };
    if cfg!(target_arch = "wasm32") || request.params.get("path").and_then(Value::as_str).is_none() {
        run_now(app, request);
    } else {
        app.imports.queue.push_back(request);
    }
}

pub(crate) fn is_transfer_only_path(state: &crate::UiState, path: &Path) -> bool {
    let roots = &state.workspace_transfer_only_roots;
    if roots.is_empty() {
        return false;
    }
    let canonical = std::fs::canonicalize(path).ok();
    roots.iter().any(|root| path.starts_with(root) || canonical.as_ref().is_some_and(|path| path.starts_with(root)))
}

fn import_request(app: &mut SoundApp, mut params: Value) -> Option<Request> {
    let within_transfer_root = |path: &Path| is_transfer_only_path(&app.ui, path);
    let marked = params.get("path").and_then(Value::as_str).map(Path::new).is_some_and(within_transfer_root);
    let transfer = marked || params.get("transfer_only").and_then(Value::as_bool) == Some(true);
    if transfer && app.engine.path.as_deref().map(Path::new).is_some_and(within_transfer_root) {
        app.ui.status = crate::localization::text("Choose playback storage outside the transfer-only folder.").into();
        return None;
    }
    if marked {
        params["transfer_only"] = json!(true);
    }
    if !cfg!(target_arch = "wasm32")
        && let Some(path) = params.get("path").and_then(Value::as_str)
    {
        match std::path::absolute(path).ok().and_then(|path| path.to_str().map(str::to_owned)) {
            Some(path) => params["path"] = json!(path),
            None => {
                app.ui.status = crate::localization::text("The audio import needs a valid absolute path.").into();
                return None;
            }
        }
    }
    let launch = ImportLaunch { document: app.doc_epoch, roots: file_access::current() };
    Some(Request { params, launch, bounced: false, resumed: false })
}

pub(crate) fn start_bounced(app: &mut SoundApp, path: &Path, start: i64, bounce: ImportLaunch) {
    if bounce.document != app.doc_epoch || cfg!(target_arch = "wasm32") {
        return;
    }
    let path = match std::path::absolute(path)
        .map_err(|error| error.to_string())
        .and_then(|path| crate::dialogs::unicode(&path).map(str::to_owned).map_err(|error| error.to_string()))
    {
        Ok(path) => path,
        Err(error) => {
            app.ui.status = failure(true, error);
            return;
        }
    };
    let params = json!({"path": path, "at": start.max(0), "source_offset": start.saturating_neg().max(0), "align_end": false});
    app.imports.queue.push_back(Request { params, launch: bounce, bounced: true, resumed: false });
}

/// Drop queued requests for the old document and reauthorize requests saved in the new one.
pub(crate) fn resume_saved(app: &mut SoundApp) {
    app.imports.queue.clear();
    app.imports.held.clear();
    if cfg!(target_arch = "wasm32") {
        return;
    }
    for pending in app.engine.take_pending_audio_imports() {
        let readable = pending.params["path"].as_str().is_some_and(|path| file_access::check_read(path).is_ok());
        let request = readable.then(|| import_request(app, pending.params.clone())).flatten();
        if let Some(mut request) = request {
            request.bounced = pending.bounced;
            request.resumed = true;
            app.imports.queue.push_back(request);
        } else {
            app.imports.held.push(pending);
        }
    }
}

/// Starts the next import, and places a finished one. Called every frame from `logic`.
pub fn step(app: &mut SoundApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        finish(app);
        while app.imports.running.is_none()
            && let Some(request) = app.imports.queue.pop_front()
        {
            if request.belongs_to(app) {
                spawn(app, request, ctx);
                break;
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        while let Some(request) = app.imports.queue.pop_front() {
            run_now(app, request);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn(app: &mut SoundApp, request: Request, ctx: &egui::Context) {
    let path = request.params.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
    let name = std::path::Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
    let rate = app.engine.session().sample_rate.hz();
    let depth = (request.params.get("convert_bit_depth").and_then(Value::as_bool) == Some(true)).then_some(app.engine.session().bit_depth);
    let reinterpret = request.params.get("reinterpret_sample_rate").and_then(Value::as_bool) == Some(true);
    let dither = request.params.get("dither").and_then(Value::as_bool).unwrap_or(true);
    let preserve_native = request.params.get("preserve_native").and_then(Value::as_bool).unwrap_or(false);
    let quality =
        request.params.get("resample_quality").and_then(Value::as_str).and_then(soundcraft_engine::io::ResampleQuality::parse).unwrap_or_default();
    let launch = request.launch.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    let work = move || {
        let decode = || {
            let mut decoded = if reinterpret && !preserve_native {
                soundcraft_engine::io::decode_import_reinterpreted(&path, rate, quality)
            } else {
                soundcraft_engine::io::decode_import_with_quality(&path, rate, preserve_native, quality)
            }
            .map_err(|e| e.to_string())?;
            if let Some(depth) = depth {
                decoded.convert_depth(depth, dither);
            }
            Ok(decoded)
        };
        let r = with_launch_access(launch.roots.as_ref(), decode);
        let _ = tx.send(r);
        ctx.request_repaint();
    };
    match std::thread::Builder::new().name("audio-import".into()).spawn(work) {
        // No status line here: it may hold the previous file's failure, and the progress note names this file.
        Ok(_) => app.imports.running = Some(Running { request, name, rate, rx }),
        // No thread to spare: import the old way rather than not at all.
        Err(_) => {
            run_now(app, request);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn finish(app: &mut SoundApp) {
    let Some(r) = &app.imports.running else { return };
    let done = match r.rx.try_recv() {
        Ok(done) => done,
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(format!("{}: the import stopped", r.name)),
    };
    let Some(Running { request, name, rate, .. }) = app.imports.running.take() else { return };
    if !request.belongs_to(app) {
        return;
    }
    // The session changed rate meanwhile (another session was opened): decode again for it.
    if rate != app.engine.session().sample_rate.hz() {
        app.imports.queue.push_front(request);
        return;
    }
    match done {
        Ok(decoded) => {
            let bounced = request.bounced;
            let pending = request.resumed.then(|| request.pending());
            app.engine.offer_import(decoded);
            if run_now(app, request) {
                app.ui.status = if bounced {
                    crate::localized_format!("Bounced and imported {name}", name = name)
                } else {
                    crate::localized_format!("Imported {name}", name = name)
                };
            } else if let Some(pending) = pending {
                app.imports.held.push(pending);
            }
            app.engine.drop_offered_imports();
        }
        Err(e) => {
            app.ui.status = failure(request.bounced, e);
            if request.resumed {
                app.imports.held.push(request.pending());
            }
        }
    }
}

/// Runs `file.import_audio` on this thread; the status line shows a failure. True on success.
fn run_now(app: &mut SoundApp, request: Request) -> bool {
    if !request.belongs_to(app) {
        return false;
    }
    let bounced = request.bounced;
    let apply = || app.run("file.import_audio", request.params);
    let result = with_launch_access(request.launch.roots.as_ref(), apply);
    match result {
        Ok(_) => true,
        Err(e) => {
            app.ui.status = failure(bounced, e);
            false
        }
    }
}

/// A small, non-blocking note while files import: the rest of the app stays usable.
pub fn show(app: &SoundApp, ctx: &egui::Context) {
    let Some((name, waiting)) = app.imports.label() else { return };
    egui::Area::new(egui::Id::unique("audio_import_progress")).anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -40.0)).interactable(false).show(
        ctx,
        |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    let more = if waiting > 0 { format!(" ({waiting} more)") } else { String::new() };
                    ui.label(crate::localized_format!("Importing {name}{more}", name = name, more = more));
                });
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, SoundApp};
    use serde_json::json;

    fn tone_wav(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("sc-ui-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tone: Vec<f32> = (0..9_600).map(|i| (i as f32 * 0.05).sin() * 0.2).collect();
        let buf = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![tone.clone(), tone] };
        let bytes = craft_audio::encode(&buf, &craft_audio::EncodeOptions::default()).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn settle(app: &mut SoundApp, ctx: &egui::Context) {
        for _ in 0..2_000 {
            step(app, ctx);
            if !app.imports.busy() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("import never finished");
    }

    /// Issue #597: starting an import returns at once; the clip lands, as one undo step, later.
    #[test]
    fn import_runs_in_the_background_and_places_one_undoable_clip() {
        let ctx = egui::Context::default();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let wav = tone_wav("bg.wav");
        start(&mut app, json!({"path": wav, "at": 480}));
        assert!(app.imports.busy());
        assert!(app.engine.session().tracks.is_empty(), "nothing is placed before the audio is ready");
        settle(&mut app, &ctx);
        let s = app.engine.session();
        assert_eq!(s.tracks.len(), 1);
        assert_eq!(s.tracks[0].clips()[0].start, 480);
        assert_eq!(s.sources[0].frames, 9_600);
        assert!(app.ui.status.starts_with("Imported bg.wav"), "{}", app.ui.status);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.engine.session().tracks.is_empty());
    }

    #[test]
    fn imports_queue_and_a_bad_file_reports_without_stopping_the_rest() {
        let ctx = egui::Context::default();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let junk = tone_wav("junk.wav");
        std::fs::write(&junk, b"not audio").unwrap();
        let good = tone_wav("good.wav");
        start(&mut app, json!({"path": junk}));
        start(&mut app, json!({"path": good}));
        step(&mut app, &ctx);
        assert_eq!(app.imports.label().map(|l| l.1), Some(1), "the second waits for the first");
        settle(&mut app, &ctx);
        assert_eq!(app.engine.session().tracks.len(), 1, "the good file still imports");
    }

    /// Issue #1089: several files picked in one Browse go to the queue, one entry each.
    #[test]
    fn several_paths_import_one_after_another() {
        let ctx = egui::Context::default();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let (a, b, c) = (tone_wav("many-a.wav"), tone_wav("many-b.wav"), tone_wav("many-c.wav"));
        start(&mut app, json!({"paths": [a, b, c]}));
        assert_eq!(app.imports.queue.len(), 3);
        step(&mut app, &ctx);
        assert_eq!(app.imports.label().map(|l| l.1), Some(2), "the other two wait for the first");
        settle(&mut app, &ctx);
        assert_eq!(app.engine.session().tracks.len(), 3);
    }

    #[test]
    fn a_failed_import_stays_on_the_status_line_while_the_next_one_starts() {
        let ctx = egui::Context::default();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let junk = tone_wav("junk-status.wav");
        std::fs::write(&junk, b"not audio").unwrap();
        start(&mut app, json!({"path": junk}));
        start(&mut app, json!({"path": tone_wav("next-status.wav")}));
        for _ in 0..2_000 {
            step(&mut app, &ctx);
            if app.imports.label().is_some_and(|(name, _)| name == "next-status.wav") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.imports.label().is_some_and(|(name, _)| name == "next-status.wav"), "the second import never started");
        assert!(!app.ui.status.is_empty() && !app.ui.status.starts_with("Importing"), "the failure was overwritten: {}", app.ui.status);
        settle(&mut app, &ctx);
    }
}
