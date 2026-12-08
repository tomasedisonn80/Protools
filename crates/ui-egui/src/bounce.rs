//! Bounce Mix renders a slice per frame behind a progress window, so the app keeps drawing and the
//! bounce can be cancelled.

use crate::SoundApp;
use crate::import::{ImportLaunch, start_bounced, with_launch_access};
use crate::theme::{Tokens, bold};
use serde_json::Value;
use soundcraft_engine::cmd::{BounceBatch, BounceFileOutcome, BounceFileReport, NamedBounceSource, bounce_batch_job, delivery_reports};
use soundcraft_engine::{
    Result, file_access,
    io::{Bounce, BounceDelivery, MovieBounce},
};

enum Delivery {
    Single(Box<Bounce>),
    Batch(Box<BounceBatch>),
    Movie(Box<MovieBounce>),
}

enum Done {
    Audio(BounceDelivery),
    Batch,
    Movie,
}

/// The bounce together with the document and file scope that launched it.
pub struct RunningBounce {
    job: Delivery,
    launch: ImportLaunch,
    import_back: bool,
}

impl RunningBounce {
    pub fn path(&self) -> &std::path::Path {
        match &self.job {
            Delivery::Single(job) => job.path(),
            Delivery::Batch(job) => job.path(),
            Delivery::Movie(job) => job.path(),
        }
    }

    pub fn range(&self) -> soundcraft_time::Range {
        match &self.job {
            Delivery::Single(job) => job.range(),
            Delivery::Batch(job) => job.range(),
            Delivery::Movie(job) => job.range(),
        }
    }

    pub fn progress(&self) -> f32 {
        match &self.job {
            Delivery::Single(job) => job.progress(),
            Delivery::Batch(job) => job.progress(),
            Delivery::Movie(job) => job.progress(),
        }
    }
}

/// Starts the bounce `file.bounce_mix` runs for `params`.
pub fn start(app: &mut SoundApp, params: &Value) {
    start_job(app, params, false);
}

pub fn start_movie(app: &mut SoundApp, params: &Value) {
    start_job(app, params, true);
}

fn start_job(app: &mut SoundApp, params: &Value, movie: bool) {
    if app.bounce.is_some() {
        app.ui.status = crate::localization::text("A bounce is already running").into();
        return;
    }
    // Third-party plugins keep state the session can't see: store it first.
    app.capture_plugin_states();
    let prepare = || -> Result<Delivery> {
        if movie {
            return soundcraft_engine::cmd::movie_bounce_job(&app.engine, params).map(|job| Delivery::Movie(Box::new(job)));
        }
        match bounce_batch_job(&app.engine, params)? {
            Some(job) => Ok(Delivery::Batch(Box::new(job))),
            None => soundcraft_engine::cmd::bounce_job(&app.engine, params).map(|job| Delivery::Single(Box::new(job))),
        }
    };
    match prepare() {
        Ok(job) => {
            let launch = ImportLaunch { document: app.doc_epoch, roots: file_access::current() };
            let import_back = !movie && !cfg!(target_arch = "wasm32") && params.get("import_back").and_then(Value::as_bool).unwrap_or(false);
            app.bounce = Some(RunningBounce { job, launch, import_back });
        }
        Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
    }
}

/// Launch an incremental track-file bounce from a snapshot, including live hosted state.
pub(crate) fn start_track(app: &mut SoundApp, params: &Value) {
    if app.bounce.is_some() {
        app.ui.status = crate::localization::text("A bounce is already running").into();
        return;
    }
    let job = if let Some(player) = &app.player {
        let mut doc = app.engine.session().clone();
        for (id, slot, data) in player.capture_states() {
            if let Some(track) = doc.track_mut(id) {
                let insert = if slot == soundcraft_mix::INSTRUMENT_SLOT {
                    track.instrument.as_mut()
                } else {
                    track.mixer.inserts.get_mut(slot).and_then(Option::as_mut)
                };
                if let Some(insert) = insert {
                    insert.set_state_bytes(&data);
                }
            }
        }
        let mut snapshot = soundcraft_engine::Engine::new(doc);
        snapshot.path.clone_from(&app.engine.path);
        soundcraft_engine::cmd::track_bounce_job(&snapshot, params)
    } else {
        soundcraft_engine::cmd::track_bounce_job(&app.engine, params)
    };
    match job {
        Ok(job) => {
            let launch = ImportLaunch { document: app.doc_epoch, roots: file_access::current() };
            app.bounce = Some(RunningBounce { job: Delivery::Single(Box::new(job)), launch, import_back: false });
        }
        Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
    }
}

/// Render one slice while the progress window remains responsive.
pub fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(mut bounce) = app.bounce.take() else { return };
    let completion = with_launch_access(bounce.launch.roots.as_ref(), || match &mut bounce.job {
        Delivery::Single(job) => Ok(job.step_delivery(slice()).map(Done::Audio)),
        Delivery::Batch(job) => Ok(job.step(slice()).then_some(Done::Batch)),
        Delivery::Movie(job) => job.step(slice()).map(|done| done.map(|_| Done::Movie)),
    });
    match completion {
        Ok(None) => {
            let wait = match &bounce.job {
                Delivery::Single(job) => job.wait_for_block(),
                Delivery::Batch(job) => job.wait_for_block(),
                Delivery::Movie(_) => std::time::Duration::ZERO,
            };
            app.bounce = Some(bounce);
            ctx.request_repaint_after(wait);
        }
        Ok(Some(Done::Audio(delivery))) => report_audio(app, bounce, delivery),
        Ok(Some(Done::Batch)) => {
            if let Delivery::Batch(job) = bounce.job {
                let at = job.range().start;
                report_files(app, job.into_reports(), at, bounce.launch, bounce.import_back);
            }
        }
        Ok(Some(Done::Movie)) => {
            let name = bounce.path().file_name().unwrap_or_default().to_string_lossy();
            app.ui.status = crate::localized_format!("Bounced movie {name}", name = name);
        }
        Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
    }
}

fn report_audio(app: &mut SoundApp, bounce: RunningBounce, delivery: BounceDelivery) {
    if delivery.companion.is_some()
        && let Delivery::Single(job) = &bounce.job
    {
        let source = NamedBounceSource { name: job.source_name().into(), source: job.source_bus() };
        report_files(app, delivery_reports(source, delivery), bounce.range().start, bounce.launch, bounce.import_back);
        return;
    }
    match delivery.master.result {
        Ok(done) => {
            app.ui.status = crate::localized_format!(
                "Bounced {} (peak {:.1} dBFS, {:.1} LUFS)",
                bounce.path().file_name().unwrap_or_default().to_string_lossy(),
                done.peak_db,
                done.lufs
            );
            if bounce.import_back {
                start_bounced(app, bounce.path(), bounce.range().start, bounce.launch.clone());
            }
        }
        Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
    }
}

fn report_files(app: &mut SoundApp, files: Vec<BounceFileReport>, start: i64, launch: ImportLaunch, import_back: bool) {
    let mut written = 0;
    for file in &files {
        if matches!(file.outcome, BounceFileOutcome::Written { .. }) {
            written += 1;
            if import_back && !file.companion {
                start_bounced(app, &file.path, start, launch.clone());
            }
        }
    }
    app.ui.status = crate::localized_format!("Wrote {written} of {total} bounce files", written = written, total = files.len());
    app.dialogs.set(crate::dialogs::Dialog::BounceResults(files));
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
    let mut cancel = crate::framework::escape_pressed(ctx);
    egui::Modal::new(egui::Id::unique("bounce_progress")).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        ui.set_width(320.0);
        let name = bounce.path().file_name().unwrap_or_default().to_string_lossy();
        ui.label(egui::RichText::new(crate::localized_format!("Bouncing {name}", name = name)).font(bold(13.0)));
        ui.add(egui::ProgressBar::new(bounce.progress()));
        ui.horizontal(|ui| {
            cancel |= ui.button(crate::localization::text("Cancel")).clicked();
            ui.label(egui::RichText::new(format!("{:.0}%", bounce.progress() * 100.0)).color(Tokens::current().text_dim));
        });
    });
    if cancel && let Some(RunningBounce { job, launch, .. }) = app.bounce.take() {
        match job {
            Delivery::Single(_) | Delivery::Movie(_) => app.ui.status = crate::localization::text("Bounce cancelled").into(),
            Delivery::Batch(job) => {
                let at = job.range().start;
                report_files(app, job.into_reports(), at, launch, false);
            }
        }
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

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn desktop_realtime_bounce_is_paced_and_prints_the_playback_only_plugin_in_every_block() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
        use std::time::{Duration, Instant};

        crate::clap_test_fixture::fixture_dir();
        let dir = scratch();
        let realtime = dir.join("Real-time.wav");
        let offline = dir.join("Offline.wav");
        let mut engine = Engine::default();
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Generated bounce"));
        let frames = 9_871;
        let samples: Vec<f32> = (0..frames).map(|i| 0.05 + (i % 73) as f32 * 0.001).collect();
        let source = soundcraft_engine::io::add_source(
            session,
            "Ramp blocks",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone(), samples.iter().map(|s| -*s).collect()] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Generated bounce", source, 0, 0, frames as i64);
        soundcraft_engine::edit::place_clip(session, track, clip);
        engine.execute("mix.insert", &json!({"track":track,"slot":0,"plugin":"clap:org.soundcraft.test.realtime-effect"})).unwrap();
        engine.execute("file.bounce_mix", &json!({"path":offline,"bit_depth":"32f","dither":false})).unwrap();
        let pick_path = realtime.clone();
        let services = Services {
            pick_save: Some(Box::new(move |purpose, _| {
                assert_eq!(purpose, "file.bounce_mix");
                Some(pick_path.clone())
            })),
            ..Default::default()
        };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "ui.bounce_dialog", "File > Bounce Mix...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(1100.0, 850.0))
            .build_ui_state(
                |ui, app| {
                    step(app, ui.ctx());
                    crate::dialogs::show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_label("Browse…").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Real-time bounce").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert!(matches!(h.state().dialogs.open, Some(crate::dialogs::Dialog::Bounce { realtime: true, .. })));
        let started = Instant::now();
        h.get_by_role_and_label(egui::Role::Button, "Bounce").click_accesskit();
        h.run_steps(2);
        assert!(!realtime.exists(), "the file must not publish after the first block");
        while h.state().bounce.is_some() && started.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(Duration::from_millis(2));
            h.run_steps(1);
        }
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_secs_f64(frames as f64 / 48_000.0), "render completed too quickly: {elapsed:?}");
        assert!(realtime.is_file(), "{}", h.state().ui.status);
        let decode = |p| craft_audio::decode(&std::fs::read(p).unwrap(), Some("wav")).unwrap().1;
        let offline = decode(&offline);
        let rt = decode(&realtime);
        assert_eq!((rt.sample_rate, rt.frames(), rt.num_channels()), (48_000, frames, 2));
        for (c, channel) in rt.channels.iter().enumerate() {
            for (i, sample) in channel.iter().enumerate() {
                let expected = samples[i] * if c == 0 { 1.0 } else { -1.0 };
                assert!((offline.channels[c][i] - expected).abs() < 2e-6, "offline signal {c}/{i}");
                assert!((sample - 2.0 * expected).abs() < 2e-6, "real-time signal {c}/{i}");
            }
        }
        eprintln!("{} frames captured in {:.3} seconds", frames, elapsed.as_secs_f64());
        std::fs::remove_dir_all(dir).unwrap();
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
