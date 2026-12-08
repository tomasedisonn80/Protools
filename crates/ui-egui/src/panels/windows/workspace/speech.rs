use crate::{
    Services,
    localization::{error_text, text},
    services::RecognizeSpeechFn,
};
use soundcraft_engine::{
    file_access,
    io::{WorkspaceSpeechIndex, index_workspace_speech, load_workspace_speech},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
};

type Completion = Result<Option<WorkspaceSpeechIndex>, String>;

#[derive(Default)]
pub(super) struct SpeechPanel {
    open: bool,
    folder: PathBuf,
    query: String,
    worker: Option<Worker>,
    error: Option<String>,
    index: Option<WorkspaceSpeechIndex>,
    matches: Vec<usize>,
    selected: Option<usize>,
}

struct Worker {
    canceled: Arc<AtomicBool>,
    completion: Receiver<Completion>,
    analyzing: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

impl SpeechPanel {
    pub(super) fn close(&mut self) {
        *self = Self::default();
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, services: &Services, root: &Path) -> bool {
        if ui.toggle_value(&mut self.open, text("Media Transcripts")).changed() && !self.open {
            self.close();
        }
        if !self.open {
            return false;
        }
        let Some(cache) = services.workspace_speech_index.as_deref() else {
            announce(ui, text("Media transcripts require writable desktop profile storage."));
            return true;
        };
        if self.folder != root {
            self.folder = root.to_owned();
            self.index = None;
            self.selected = None;
            self.matches.clear();
            self.start(ui.ctx(), cache, None);
        }
        self.finish();
        ui.horizontal_wrapped(|ui| {
            let ready = services.recognize_speech.is_some() && self.worker.is_none();
            if ui.add_enabled(ready, egui::Button::new(text("Analyze Folder Speech"))).clicked() {
                self.start(ui.ctx(), cache, services.recognize_speech.clone());
            }
            if self.worker.as_ref().is_some_and(|worker| worker.analyzing) && ui.button(text("Cancel Analysis")).clicked() {
                self.worker = None;
                self.error = Some(text("Speech analysis cancelled.").into());
            }
        });
        if services.recognize_speech.is_none() {
            ui.label(text("Local speech recognition is unavailable."));
        }
        if let Some(worker) = &self.worker {
            announce(ui, text(if worker.analyzing { "Analyzing folder speech…" } else { "Loading media transcripts…" }));
        }
        if let Some(error) = &self.error {
            announce(ui, error);
        }
        let Some(index) = &self.index else {
            if self.worker.is_none() && self.error.is_none() {
                announce(ui, text("No saved transcripts for this folder."));
            }
            return true;
        };
        announce(ui, crate::localized_format!("Indexed audio files: {count}", count = index.transcripts().len()));
        if index.skipped > 0 {
            announce(ui, crate::localized_format!("Files skipped or changed: {count}", count = index.skipped));
            ui.label(text("Only readable audio within the three-minute and decoded-size limits is indexed."));
        }
        if index.limited {
            announce(ui, text("The folder exceeds the speech index limits. Analyze smaller folders for more results."));
        }
        let query_changed = ui
            .horizontal_wrapped(|ui| {
                let label = ui.label(text("Spoken phrase"));
                ui.add(egui::TextEdit::singleline(&mut self.query).char_limit(256)).labelled_by(label.id).changed()
            })
            .inner;
        if query_changed {
            self.filter();
        }
        self.results(ui);
        true
    }

    fn start(&mut self, ctx: &egui::Context, cache: &Path, recognize: Option<RecognizeSpeechFn>) {
        self.worker = None;
        self.error = None;
        let root = self.folder.clone();
        let cache = cache.to_owned();
        let ctx = ctx.clone();
        let scope = file_access::current();
        let (sender, completion) = channel();
        let canceled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&canceled);
        let analyzing = recognize.is_some();
        match std::thread::Builder::new().name("workspace-speech".into()).spawn(move || {
            let result = file_access::confine(scope.as_ref(), || {
                match recognize {
                    Some(recognize) => index_workspace_speech(&root, &cache, &stop, |audio, canceled| recognize(audio, canceled)),
                    None => load_workspace_speech(&root, &cache, &stop),
                }
                .map_err(|error| error.to_string())
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        }) {
            Ok(_) => self.worker = Some(Worker { canceled, completion, analyzing }),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn finish(&mut self) {
        let Some(worker) = &self.worker else { return };
        match worker.completion.try_recv() {
            Ok(Ok(index)) => {
                self.worker = None;
                self.index = index;
                self.selected = None;
                self.filter();
            }
            Ok(Err(error)) => {
                self.worker = None;
                self.error = Some(error_text(&error));
            }
            Err(TryRecvError::Disconnected) => {
                self.worker = None;
                self.error = Some(text("The media transcript worker stopped unexpectedly.").into());
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    fn filter(&mut self) {
        self.matches = self
            .index
            .iter()
            .flat_map(|index| index.transcripts().iter())
            .enumerate()
            .filter_map(|(i, transcript)| transcript.matches_phrase(&self.query).then_some(i))
            .collect();
        self.selected = self.selected.filter(|i| self.matches.contains(i));
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        let Some(index) = &self.index else { return };
        if self.matches.is_empty() {
            announce(ui, text("No matching media transcripts."));
        }
        egui::ScrollArea::vertical().id_salt("speech-results").max_height(140.0).show(ui, |ui| {
            for &i in &self.matches {
                let name = index.transcripts()[i].relative_path().to_string_lossy();
                if ui.selectable_label(self.selected == Some(i), name).clicked() {
                    self.selected = Some(i);
                }
            }
        });
        if let Some(transcript) = self.selected.and_then(|i| index.transcripts().get(i)) {
            let words = transcript.words();
            if words.is_empty() {
                ui.label(text("No speech was recognized in this file."));
                return;
            }
            ui.label(text("Timed words (milliseconds)"));
            let row_height = ui.text_style_height(&egui::TextStyle::Body);
            egui::ScrollArea::vertical().id_salt(("speech-timed-words", self.selected)).max_height(180.0).show_rows(
                ui,
                row_height,
                words.len(),
                |ui, rows| {
                    for word in &words[rows] {
                        ui.label(crate::localized_format!("{start}–{end} ms · {word}", start = word.start_ms, end = word.end_ms, word = &word.text));
                    }
                },
            );
        }
    }
}

fn announce(ui: &mut egui::Ui, message: impl AsRef<str>) {
    let message = message.as_ref();
    let status = ui.label(message);
    status.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, message));
    ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

#[cfg(test)]
mod tests {
    use crate::{Services, SoundApp};
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_engine::{Engine, transcript::speech::recognize_local};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    fn harness(app: SoundApp) -> Harness<'static, SoundApp> {
        Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1150.0, 850.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    }

    fn wait(h: &mut Harness<'_, SoundApp>, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while h.query_by_label(label).is_none() {
            h.step();
            if Instant::now() >= deadline {
                h.get_by_label(label);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "Requires the optional PocketSphinx interpreter and two generated speech fixtures"]
    fn workspace_transcribes_external_speech_and_finds_only_the_matching_asset_after_restart() {
        let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Speech").unwrap();
        let media = fixture.join("Recordings");
        let cache = fixture.join("Profile").join("Workspace Speech");
        std::fs::create_dir(&media).unwrap();
        let files = [media.join("R17.wav"), media.join("X29.wav")];
        let bytes = ["SOUNDCRAFT_TEST_SPEECH_WAV", "SOUNDCRAFT_TEST_SECOND_SPEECH_WAV"]
            .map(|name| std::fs::read(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}"))).unwrap());
        for (file, audio) in files.iter().zip(&bytes) {
            std::fs::write(file, audio).unwrap();
        }

        let browse = media.clone();
        let services = Services {
            pick_folder: Some(Box::new(move |_| Some(browse.clone()))),
            recognize_speech: Some(Arc::new(recognize_local)),
            workspace_speech_index: Some(cache.clone()),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.ui.workspace_dir = fixture.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let initial = app.engine.session_arc();
        let mut h = harness(app);
        h.run_steps(3);
        h.get_by_label("Choose Folder…").click_accesskit();
        h.run_steps(3);
        assert_eq!(std::path::Path::new(&h.state().ui.workspace_dir), &media);
        h.get_by_label("Media Transcripts").click_accesskit();
        wait(&mut h, "No saved transcripts for this folder.");
        h.get_by_role_and_label(Role::Button, "Analyze Folder Speech").focus();
        h.step();
        h.key_press(egui::Key::Enter);
        wait(&mut h, "Indexed audio files: 2");
        h.get_by_label("R17.wav");
        h.get_by_label("X29.wav");
        assert!(Arc::ptr_eq(&initial, &h.state().engine.session_arc()));
        assert!(h.state().engine.path.is_none());
        drop(h);

        // Start with a fresh empty session and no recognizer at all. Results must come from disk.
        let services = Services { workspace_speech_index: Some(cache), ..Services::default() };
        let mut fresh = SoundApp::new(Engine::default(), None, services);
        fresh.ui.workspace_dir = media.to_str().unwrap().into();
        fresh.run("window.workspace", json!({})).unwrap();
        let empty = fresh.engine.session_arc();
        let mut h = harness(fresh);
        h.run_steps(3);
        h.get_by_label("Media Transcripts").click_accesskit();
        wait(&mut h, "Indexed audio files: 2");
        h.get_by_label("X29.wav");
        h.get_by_role_and_label(Role::TextInput, "Spoken phrase").focus();
        h.step();
        h.event(egui::Event::Text("QUICK, brown fox".into()));
        h.run_steps(2);
        h.get_by_label("R17.wav");
        assert!(h.query_by_label("X29.wav").is_none());
        h.get_by_label("R17.wav").click_accesskit();
        wait(&mut h, "Timed words (milliseconds)");
        h.get_by_label("270–560 ms · quick");
        h.get_by_label("560–910 ms · brown");
        assert!(Arc::ptr_eq(&empty, &h.state().engine.session_arc()));
        assert!(h.state().engine.path.is_none());
        for (file, expected) in files.iter().zip(&bytes) {
            assert_eq!(&std::fs::read(file).unwrap(), expected);
        }
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 2);
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
