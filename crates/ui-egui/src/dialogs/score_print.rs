//! The desktop virtual print destination. No output is touched until the user submits the job.

use crate::{SoundApp, localization::text};
use soundcraft_engine::{Engine, score::printing::PrintPlan};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

#[derive(Clone)]
pub struct ScorePrint {
    plan: Result<Arc<PrintPlan>, String>,
    active: usize,
    preview: Option<Result<egui::TextureHandle, String>>,
    job: Option<Arc<Job>>,
    error: Option<String>,
}

impl std::fmt::Debug for ScorePrint {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.debug_struct("ScorePrint").field("active", &self.active).field("printing", &self.job.is_some()).finish()
    }
}

struct Job {
    path: PathBuf,
    replies: Mutex<mpsc::Receiver<Result<Vec<u8>, String>>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ScorePrint {
    pub fn new(engine: &Engine) -> Self {
        Self { plan: PrintPlan::for_session(engine.session(), &[]).map(Arc::new), active: 0, preview: None, job: None, error: None }
    }

    fn print(&mut self, path: PathBuf, ctx: egui::Context) -> Result<(), String> {
        let plan = self.plan.as_ref().map_err(Clone::clone)?.clone();
        let path = if path.extension().is_none() { path.with_extension("pdf") } else { path };
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("soundcraft-score-print".into())
            .spawn(move || {
                let _ = tx.send(plan.pdf_while(|| !worker_cancel.load(Ordering::Relaxed)));
                ctx.request_repaint();
            })
            .map_err(|error| error.to_string())?;
        self.job = Some(Arc::new(Job { path, replies: Mutex::new(rx), cancel }));
        Ok(())
    }

    pub fn form(&mut self, app: &mut SoundApp, ui: &mut egui::Ui) -> bool {
        let plan = match &self.plan {
            Ok(plan) => plan,
            Err(error) => {
                ui.label(crate::localization::error_text(error));
                return !ui.button(text("Close")).clicked();
            }
        };
        let title = plan.title.clone();
        let count = plan.pages.len();
        ui.heading(&title);
        ui.label(text("Destination"));
        ui.label(text("Print to PDF"));
        ui.label(text("Printed parts"));
        egui::ScrollArea::vertical().id_salt("score-print-parts").max_height(80.0).show(ui, |ui| {
            for name in &plan.names {
                ui.label(name);
            }
        });
        let selected = self.active;
        ui.horizontal(|ui| {
            if ui.add_enabled(self.active > 0, egui::Button::new(text("Previous page"))).clicked() {
                self.active -= 1;
            }
            if ui.add_enabled(self.active + 1 < count, egui::Button::new(text("Next page"))).clicked() {
                self.active += 1;
            }
        });
        let page = self.active + 1;
        let first = plan.pages[self.active].start + 1;
        let last = plan.pages[self.active].end;
        let caption =
            crate::localized_format!("Page {page} of {count}, measures {first}–{last}", page = page, count = count, first = first, last = last);
        ui.label(&caption).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &caption));
        if self.active != selected {
            self.preview = None;
        }
        let preview = self.preview.get_or_insert_with(|| {
            plan.sheet(self.active, 42.0).map(|sheet| {
                let image = egui::ColorImage::from_gray([sheet.width as usize, sheet.height as usize], &sheet.gray);
                ui.ctx().load_texture("score-print-preview", image, egui::TextureOptions::LINEAR)
            })
        });
        match preview {
            Ok(texture) => {
                let size = texture.size_vec2();
                let max_height = (ui.ctx().content_rect().height() * 0.40).clamp(100.0, 300.0);
                ui.add(egui::Image::new(&*texture).fit_to_exact_size(size * (max_height / size.y)).alt_text(&caption));
            }
            Err(error) => {
                ui.label(crate::localization::error_text(error));
            }
        }
        if self.job.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            let status = text("Preparing score PDF…");
            ui.label(status).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        }
        if let Some(error) = &self.error {
            ui.label(crate::localization::error_text(error));
        }
        let mut cancel = false;
        ui.horizontal(|ui| {
            cancel = ui.button(text("Cancel")).clicked();
            if !cancel
                && ui.add_enabled(self.job.is_none() && app.services.pick_save.is_some(), egui::Button::new(text("Print"))).clicked()
                && let Some(pick) = &app.services.pick_save
                && let Some(path) = pick("file.print_score_pdf", &PathBuf::from(format!("{}.pdf", soundcraft_engine::io::sanitize_name(&title))))
            {
                self.error = self.print(path, ui.ctx().clone()).err();
            }
        });
        if cancel {
            return false;
        }
        if let Some(job) = &self.job {
            let result = job.replies.lock().ok().map(|rx| rx.try_recv());
            let finished = match result {
                Some(Ok(result)) => Some(result.and_then(|bytes| PrintPlan::deliver_pdf(&job.path, &bytes).map_err(|error| error.to_string()))),
                Some(Err(mpsc::TryRecvError::Disconnected)) | None => Some(Err(text("The score print job stopped before producing a PDF.").into())),
                Some(Err(mpsc::TryRecvError::Empty)) => None,
            };
            if let Some(finished) = finished {
                self.job = None;
                match finished {
                    Ok(()) => {
                        app.ui.status = crate::localized_format!("Printed score to PDF ({count} pages).", count = count);
                        return false;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::{ChannelFormat, Clip, TrackKind};

    #[test]
    fn desktop_score_print_previews_ordered_parts_and_pages_then_prints_pdf_or_cancels() {
        let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-score-print").unwrap();
        let target = root.join("Parts.pdf");
        let mut engine = Engine::default();
        engine.execute("file.score_setup", &json!({"title":"Printing fixture","bars_per_system":2,"paper_size":"a4","staff_height_mm":7.0})).unwrap();
        let ticks = soundcraft_time::TICKS_PER_QUARTER;
        let session = engine.session_mut();
        for (name, pitch) in [("Flute", 73), ("Cello", 43)] {
            let id = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let notes = (0..24)
                .map(|bar| Note {
                    start: bar * ticks * 4,
                    length: ticks,
                    pitch: pitch + (bar % 7) as u8,
                    velocity: 100,
                    release_velocity: 64,
                    channel: 0,
                    muted: false,
                })
                .collect();
            let clip = Clip::midi(session.new_clip_id(), name, 0, 24 * 96_000, Sequence { notes, ..Default::default() });
            session.track_mut(id).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        let plan = PrintPlan::for_session(engine.session(), &[]).unwrap();
        assert_eq!(plan.names, ["Flute", "Cello"]);
        assert!(plan.pages.len() > 1);
        assert!(plan.pages.windows(2).all(|pair| pair[0].end == pair[1].start));
        let a = plan.sheet(0, 42.0).unwrap();
        let b = plan.sheet(1, 42.0).unwrap();
        assert!(a.gray.iter().any(|value| *value < 80));
        assert_ne!(a.gray, b.gray);
        let count = plan.pages.len();
        let labels = plan
            .pages
            .iter()
            .enumerate()
            .map(|(i, range)| format!("Page {} of {count}, measures {}–{}", i + 1, range.start + 1, range.end))
            .collect::<Vec<_>>();
        let pick_target = target.clone();
        let picks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen_picks = Arc::clone(&picks);
        let services = crate::Services {
            pick_save: Some(Box::new(move |purpose, path| {
                assert_eq!(purpose, "file.print_score_pdf");
                assert_eq!(path.extension().unwrap(), "pdf");
                seen_picks.fetch_add(1, Ordering::Relaxed);
                Some(pick_target.clone())
            })),
            ..Default::default()
        };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.print_score", "File > Print Score...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(1000.0, 850.0))
            .build_ui_state(|ui, app| crate::dialogs::show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Print to PDF");
        h.get_by_label("Flute");
        h.get_by_label("Cello");
        h.get_by_role_and_label(egui::Role::Status, &labels[0]);
        h.get_by_role_and_label(egui::Role::Button, "Next page").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Status, &labels[1]);
        h.get_by_role_and_label(egui::Role::Button, "Print").click_accesskit();
        for _ in 0..300 {
            h.run_steps(1);
            if target.is_file() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let printed = std::fs::read(&target).unwrap_or_else(|error| panic!("{error}: {}", h.state().ui.status));
        assert!(printed.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&printed).contains(&format!("/Count {count}")));
        assert!(String::from_utf8_lossy(&printed).contains("/MediaBox [0 0 595.2756 841.8898]"));
        h.run_steps(2);
        assert_eq!(h.state().ui.status, format!("Printed score to PDF ({count} pages)."));
        crate::menus::invoke_menu(h.state_mut(), "file.print_score", "File > Print Score...");
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Button, "Cancel").click_accesskit();
        h.run_steps(2);
        assert_eq!(picks.load(Ordering::Relaxed), 1, "cancel cannot submit another job");
        assert_eq!(std::fs::read(&target).unwrap(), printed);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        if let Some(evidence) = std::env::var_os("SOUNDCRAFT_SCORE_PRINT_EVIDENCE") {
            std::fs::write(evidence, &printed).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
