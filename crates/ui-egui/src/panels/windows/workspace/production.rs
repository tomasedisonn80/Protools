use super::library::checked_folder;
use crate::{
    Services,
    localization::{error_text, text},
};
use soundcraft_engine::{
    file_access::{self, AutomationRoots},
    io::{WorkspaceProductionMatches, search_workspace_production_channels},
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, TryRecvError, channel},
};

type Completion = Result<Option<WorkspaceProductionMatches>, String>;

#[derive(Default)]
pub(super) struct ProductionSearch {
    open: bool,
    scene: String,
    take: String,
    folders: BTreeMap<PathBuf, bool>,
    submitted: Option<(String, String)>,
    pending: Option<Request>,
    worker: Option<Worker>,
    result: Option<Result<WorkspaceProductionMatches, String>>,
    folder_error: Option<String>,
}

struct Request {
    folders: BTreeSet<PathBuf>,
    scene: String,
    take: String,
    access: Option<Arc<AutomationRoots>>,
}

struct Worker {
    canceled: Arc<AtomicBool>,
    completion: Receiver<Completion>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

impl ProductionSearch {
    pub(super) fn close(&mut self) {
        self.open = false;
        self.submitted = None;
        self.cancel();
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, services: &Services, location: &Path) -> bool {
        if ui.toggle_value(&mut self.open, text("Production Channels")).changed() && !self.open {
            self.close();
        }
        self.finish(ui.ctx());
        if !self.open {
            return false;
        }
        let folders_changed = self.choose_folders(ui, services, location);
        let search = ui
            .horizontal_wrapped(|ui| {
                field(ui, "Scene", &mut self.scene);
                field(ui, "Take", &mut self.take);
                let ready = !self.scene.trim().is_empty() && !self.take.trim().is_empty() && self.folders.values().any(|enabled| *enabled);
                ui.add_enabled(ready, egui::Button::new(text("Find Production Channels"))).clicked()
            })
            .inner;
        if search {
            self.submitted = Some((self.scene.clone(), self.take.clone()));
        }
        if search || folders_changed {
            self.update();
        }
        self.finish(ui.ctx());
        self.show_results(ui);
        true
    }

    fn choose_folders(&mut self, ui: &mut egui::Ui, services: &Services, location: &Path) -> bool {
        let mut changed = false;
        if let Some(pick_folder) = &services.pick_folder
            && ui.add_enabled(self.folders.len() < 128, egui::Button::new(text("Add Source Folder…"))).clicked()
            && let Some(folder) = pick_folder(location)
        {
            match checked_folder(&folder) {
                Ok(folder) => {
                    changed = self.folders.insert(folder, true) != Some(true);
                    self.folder_error = None;
                }
                Err(error) => self.folder_error = Some(error),
            }
        }
        if let Some(error) = &self.folder_error {
            announce(ui, error_text(error));
        }
        let mut remove = None;
        egui::ScrollArea::vertical().id_salt("production-folders").max_height(144.0).show(ui, |ui| {
            for (path, enabled) in &mut self.folders {
                ui.push_id(path, |ui| {
                    ui.horizontal(|ui| {
                        let name = path.to_string_lossy();
                        let label = crate::localized_format!("Search {name}", name = name);
                        changed |= ui.checkbox(enabled, label).changed();
                        let label = crate::localized_format!("Remove source folder {name}", name = name);
                        if ui.small_button("×").accessible_name(&label).on_hover_text(&label).clicked() {
                            remove = Some(path.clone());
                        }
                    });
                });
            }
        });
        if let Some(remove) = remove {
            self.folders.remove(&remove);
            changed = true;
        }
        changed
    }

    fn update(&mut self) {
        self.cancel();
        let Some((scene, take)) = &self.submitted else { return };
        let folders = self.folders.iter().filter(|(_, enabled)| **enabled).map(|(path, _)| path.clone()).collect::<BTreeSet<_>>();
        if !folders.is_empty() {
            self.pending = Some(Request { folders, scene: scene.clone(), take: take.clone(), access: file_access::current() });
        }
    }

    fn cancel(&mut self) {
        if let Some(worker) = &self.worker {
            worker.canceled.store(true, Ordering::Relaxed);
        }
        self.pending = None;
        self.result = None;
    }

    fn finish(&mut self, ctx: &egui::Context) {
        if let Some(worker) = &self.worker {
            let result = match worker.completion.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(text("Production channel search stopped unexpectedly.").into()),
            };
            if !worker.canceled.load(Ordering::Relaxed) {
                self.result = result.transpose();
            }
            self.worker = None;
        }
        if let Some(request) = self.pending.take() {
            match start_worker(request, ctx.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => self.result = Some(Err(error.to_string())),
            }
        }
    }

    fn show_results(&self, ui: &mut egui::Ui) {
        if self.pending.is_some() || self.worker.as_ref().is_some_and(|worker| !worker.canceled.load(Ordering::Relaxed)) {
            announce(ui, text("Finding production channels…"));
        }
        match &self.result {
            Some(Err(error)) => announce(ui, error_text(error)),
            Some(Ok(report)) => {
                announce(ui, crate::localized_format!("Matching recordings: {}", report.candidates.len()));
                if report.skipped > 0 {
                    announce(ui, crate::localized_format!("Skipped {} unreadable entries.", report.skipped));
                }
                if report.limited {
                    announce(ui, text("The production channel search reached its scan limit."));
                }
                egui::ScrollArea::vertical().id_salt("production-candidates").max_height(300.0).show(ui, |ui| {
                    for candidate in &report.candidates {
                        let filename = candidate.path.file_name().unwrap_or_default().to_string_lossy();
                        ui.strong(filename).on_hover_text(candidate.path.to_string_lossy());
                        ui.label(crate::localized_format!("Channels: {}", candidate.channels));
                        for (channel, name) in &candidate.names {
                            ui.label(crate::localized_format!("{channel} — {name}", channel = channel, name = name));
                        }
                    }
                });
            }
            None => {}
        }
    }
}

fn field(ui: &mut egui::Ui, label: &'static str, value: &mut String) {
    let label = ui.label(text(label));
    ui.add(egui::TextEdit::singleline(value).desired_width(116.0).char_limit(128)).labelled_by(label.id);
}

fn announce(ui: &mut egui::Ui, message: impl Into<egui::WidgetText>) {
    let status = ui.label(message);
    ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

fn start_worker(request: Request, ctx: egui::Context) -> std::io::Result<Worker> {
    let canceled = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&canceled);
    let (send, completion) = channel();
    std::thread::Builder::new().name("workspace-production".into()).spawn(move || {
        let result = crate::import::with_launch_access(request.access.as_ref(), || {
            search_workspace_production_channels(&request.folders, &request.scene, &request.take, || stopped.load(Ordering::Relaxed))
                .map_err(|error| error.to_string())
        });
        let _ = send.send(result);
        ctx.request_repaint();
    })?;
    Ok(Worker { canceled, completion })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use crate::{Services, SoundApp};
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_engine::{
        Engine,
        file_access::{AutomationRoots, confine},
    };
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn write_recording(path: &Path, scene: &str, take: &str, channel: &str, sample: f32) -> Vec<u8> {
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![sample; 96], vec![-sample; 96]] };
        let bwf = craft_audio::BwfInfo::default().with_originator("SoundCraft fixture");
        let mut wav = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default().with_bwf(bwf)).unwrap();
        let tags = format!(
            "<BWFXML><SCENE>{scene}</SCENE><TAKE>{take}</TAKE><TRACK_LIST><TRACK><CHANNEL_INDEX>8</CHANNEL_INDEX><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>{channel}</NAME></TRACK></TRACK_LIST></BWFXML>"
        );
        wav.extend_from_slice(b"iXML");
        wav.extend_from_slice(&(tags.len() as u32).to_le_bytes());
        wav.extend_from_slice(tags.as_bytes());
        if tags.len() % 2 == 1 {
            wav.push(0);
        }
        let size = (wav.len() as u32).saturating_sub(8);
        wav[4..8].copy_from_slice(&size.to_le_bytes());
        std::fs::write(path, &wav).unwrap();
        wav
    }

    fn wait_for(h: &mut Harness<'_, SoundApp>, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while h.query_by_label(label).is_none() {
            h.step();
            assert!(Instant::now() < deadline, "Workspace did not display {label}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn workspace_finds_production_channels_only_in_selected_folders_without_importing_media() {
        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Production-Search").unwrap().canonicalize().unwrap();
        let north = fixture.join("North");
        let south = fixture.join("South");
        let denied = fixture.join("Unchosen");
        for folder in [&north, &south, &denied] {
            std::fs::create_dir(folder).unwrap();
        }
        let coast = north.join("Coast.wav");
        let hill = south.join("Hill.wav");
        let paths = [&coast, &hill];
        let originals = [write_recording(&coast, "46B", "07", "Boom", 0.125), write_recording(&hill, "46B", "07", "Plant", -0.375)];
        write_recording(&north.join("Wrong Scene.wav"), "47A", "07", "Distractor", 0.25);
        write_recording(&south.join("Wrong Take.wav"), "46B", "08", "Distractor", 0.25);
        write_recording(&denied.join("Denied.wav"), "46B", "07", "Excluded", 0.5);

        let scope = AutomationRoots::new(&[&north, &south], &[]).unwrap().unwrap();
        confine(Some(&scope), || {
            let choices = std::cell::RefCell::new([north.clone(), south.clone()].into_iter());
            let services = Services { pick_folder: Some(Box::new(move |_| choices.borrow_mut().next())), ..Services::default() };
            let mut app = SoundApp::new(Engine::default(), None, services);
            app.ui.workspace_dir = north.to_str().unwrap().into();
            app.run("window.workspace", json!({})).unwrap();
            let before = app.engine.session_arc();
            let mut h =
                Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
                    |ui, app: &mut SoundApp| {
                        app.logic(&ui.ctx().clone());
                        app.ui(ui);
                    },
                    app,
                );
            h.run_steps(3);
            h.get_by_label("Production Channels").click_accesskit();
            wait_for(&mut h, "Add Source Folder…");
            for folder in [&north, &south] {
                h.get_by_label("Add Source Folder…").click_accesskit();
                wait_for(&mut h, &format!("Search {}", folder.display()));
            }
            for (field, value) in [("Scene", "46b"), ("Take", "07")] {
                h.get_by_role_and_label(Role::TextInput, field).focus();
                h.run_steps(2);
                h.event(egui::Event::Text(value.into()));
                h.run_steps(2);
            }
            h.get_by_role_and_label(Role::Button, "Find Production Channels").click_accesskit();
            wait_for(&mut h, "Matching recordings: 2");
            for label in ["Coast.wav", "Hill.wav", "2 — Boom", "2 — Plant"] {
                h.get_by_label(label);
            }
            for label in ["Wrong Scene.wav", "Wrong Take.wav", "Denied.wav", "8 — Boom"] {
                assert!(h.query_by_label(label).is_none());
            }
            h.get_by_role_and_label(Role::CheckBox, &format!("Search {}", north.display())).click_accesskit();
            wait_for(&mut h, "Matching recordings: 1");
            h.get_by_label("Hill.wav");
            h.get_by_label("2 — Plant");
            assert!(h.query_by_label("Coast.wav").is_none());
            assert!(h.query_by_label("2 — Boom").is_none());
            assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));

            let mut engine = Engine::default();
            let report = engine.execute("workspace.find_production_channels", &json!({"scene":"46B","take":"07","roots":[south]})).unwrap();
            let matches = report["candidates"].as_array().unwrap();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0]["path"], json!(hill));
            assert_eq!(matches[0]["names"]["2"], "Plant");
            assert!(engine.execute("workspace.find_production_channels", &json!({"scene":"46B","take":"07","roots":[denied]})).is_err());
            for (path, bytes) in paths.iter().zip(&originals) {
                assert_eq!(&std::fs::read(path).unwrap(), bytes);
            }
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
