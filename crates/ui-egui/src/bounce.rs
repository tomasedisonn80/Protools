//! Bounce Mix renders a slice per frame behind a progress window, so the app keeps drawing and the
//! bounce can be cancelled.

use crate::SoundApp;
use crate::import::{BounceImport, start_bounced, with_launch_access};
use crate::theme::{Tokens, bold};
use serde_json::Value;
use soundcraft_engine::{file_access, io::Bounce};

/// The bounce together with the document and file scope that launched it.
pub struct RunningBounce {
    job: Bounce,
    launch: BounceImport,
    import_back: bool,
}

impl RunningBounce {
    pub fn path(&self) -> &std::path::Path {
        self.job.path()
    }

    pub fn range(&self) -> soundcraft_time::Range {
        self.job.range()
    }

    pub fn progress(&self) -> f32 {
        self.job.progress()
    }
}

/// Starts the bounce `file.bounce_mix` runs for `params`; [`step`] renders it.
pub fn start(app: &mut SoundApp, params: &Value) {
    if app.bounce.is_some() {
        app.ui.status = crate::localization::text("A bounce is already running").into();
        return;
    }
    // Third-party plugins keep state the session can't see: store it first.
    app.capture_plugin_states();
    match soundcraft_engine::cmd::bounce_job(&app.engine, params) {
        Ok(job) => {
            let launch = BounceImport { document: app.doc_epoch, roots: file_access::current() };
            let import_back = !cfg!(target_arch = "wasm32") && params.get("import_back").and_then(Value::as_bool).unwrap_or(false);
            app.bounce = Some(RunningBounce { job, launch, import_back });
        }
        Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
    }
}

/// Renders the running bounce for a moment. Called from `logic`, which eframe keeps calling while
/// the window is hidden as long as a repaint is requested, so a bounce doesn't pause then.
pub fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(mut bounce) = app.bounce.take() else { return };
    let completion = with_launch_access(bounce.launch.roots.as_ref(), || bounce.job.step(slice()));
    match completion {
        Ok(None) => {
            app.bounce = Some(bounce);
            ctx.request_repaint();
        }
        Ok(Some(done)) => {
            let job = &bounce.job;
            app.ui.status = crate::localized_format!(
                "Bounced {} (peak {:.1} dBFS, {:.1} LUFS)",
                job.path().file_name().unwrap_or_default().to_string_lossy(),
                done.peak_db,
                done.lufs
            );
            if bounce.import_back {
                start_bounced(app, job.path(), job.range().start, bounce.launch);
            }
        }
        Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
    }
}

/// Refuses to replace the session while a bounce holds its own copy: two large sessions could run
/// out of memory. True when refused; the status line says why.
pub fn refuses_session_switch(app: &mut SoundApp) -> bool {
    if app.bounce.is_some() {
        app.ui.status = crate::localization::text("Finish or cancel the bounce first").into();
    }
    app.bounce.is_some()
}

/// Whether to render another block in this call: for 30 ms.
#[cfg(not(target_arch = "wasm32"))]
fn slice() -> impl FnMut() -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(30);
    move || std::time::Instant::now() < until
}

/// The browser has no `Instant` (it panics there), so a call renders 32 blocks.
#[cfg(target_arch = "wasm32")]
fn slice() -> impl FnMut() -> bool {
    let mut blocks = 32;
    move || {
        blocks -= 1;
        blocks > 0
    }
}

/// Shows how far the running bounce got, with Cancel (or Esc).
pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(bounce) = &app.bounce else { return };
    let job = &bounce.job;
    let mut cancel = crate::framework::escape_pressed(ctx);
    egui::Modal::new(egui::Id::unique("bounce_progress")).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        ui.set_width(320.0);
        let name = job.path().file_name().unwrap_or_default().to_string_lossy();
        ui.label(egui::RichText::new(crate::localized_format!("Bouncing {name}", name = name)).font(bold(13.0)));
        ui.add(egui::ProgressBar::new(job.progress()));
        ui.horizontal(|ui| {
            cancel |= ui.button(crate::localization::text("Cancel")).clicked();
            ui.label(egui::RichText::new(format!("{:.0}%", job.progress() * 100.0)).color(Tokens::current().text_dim));
        });
    });
    if cancel {
        app.bounce = None;
        app.ui.status = crate::localization::text("Bounce cancelled").into();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::{SoundApp, start, step};
    use crate::{Services, import};
    use serde_json::json;
    use soundcraft_engine::{Engine, file_access};
    use std::path::PathBuf;

    fn scratch() -> PathBuf {
        soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Bounce-Import").unwrap()
    }

    fn render_delivery(app: &mut SoundApp, ctx: &egui::Context) {
        assert!(app.bounce.is_some(), "{}", app.ui.status);
        for _ in 0..100 {
            step(app, ctx);
            if app.bounce.is_none() {
                return;
            }
        }
        panic!("short fixture bounce did not finish");
    }

    fn finish_import(app: &mut SoundApp, ctx: &egui::Context) {
        for _ in 0..1000 {
            import::step(app, ctx);
            if !app.imports.busy() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("bounce import did not finish");
    }

    #[test]
    fn a_bounce_import_never_crosses_documents_while_queued_or_decoding() {
        let dir = scratch();
        let ctx = egui::Context::default();
        for decoding in [false, true] {
            let mut app = SoundApp::new(Engine::default(), None, Services::default());
            let file = dir.join(format!("Delivery {decoding}.wav"));
            start(&mut app, &json!({"path": file, "start": 500, "end": 600, "import_back": true}));
            render_delivery(&mut app, &ctx);
            assert!(app.imports.busy());
            if decoding {
                import::step(&mut app, &ctx);
                assert!(app.imports.busy());
            }
            app.run("session.new", json!({"name": "Another session"})).unwrap();
            finish_import(&mut app, &ctx);
            assert_eq!(app.engine.session().name, "Another session");
            assert!(app.engine.session().tracks.is_empty());
            assert!(app.engine.session().sources.is_empty());
            assert!(file.is_file());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn published_bounce_import_keeps_the_launch_read_root() {
        let dir = scratch();
        let readable = dir.join("Readable");
        let writable = dir.join("Writable");
        for folder in [&readable, &writable] {
            std::fs::create_dir(folder).unwrap();
        }
        let file = writable.join("Delivery.wav");
        let roots = file_access::AutomationRoots::new(&[&readable], &[&writable]).unwrap().unwrap();
        let ctx = egui::Context::default();
        let mut app = SoundApp::new(Engine::default(), None, Services::default());
        file_access::confine(Some(&roots), || {
            start(&mut app, &json!({"path": file, "start": 500, "end": 600, "import_back": true}));
        });
        // Completion and the worker no longer run in the initiating command's scope.
        render_delivery(&mut app, &ctx);
        finish_import(&mut app, &ctx);
        assert!(file.is_file());
        assert!(app.ui.status.contains("outside the read root"), "{}", app.ui.status);
        assert!(app.engine.session().tracks.is_empty());
        assert!(app.engine.session().sources.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bounce_import_aligns_a_delivery_that_starts_before_project_zero() {
        let dir = scratch();
        let file = dir.join("Padded.wav");
        let ctx = egui::Context::default();
        let mut app = SoundApp::new(Engine::default(), None, Services::default());
        let session = app.engine.session_mut();
        session.frame_rate = soundcraft_time::FrameRate::Fps25;
        session.timecode_start = 500;
        start(&mut app, &json!({"path": file, "start": 0, "end": 900, "pad_to_frame": true, "import_back": true}));
        render_delivery(&mut app, &ctx);
        finish_import(&mut app, &ctx);
        let session = app.engine.session();
        let clip = &session.tracks[0].clips()[0];
        assert_eq!((clip.start, clip.source_offset(), clip.length), (0, 500, 1420));
        assert_eq!(session.sources[0].frames, 1920);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
