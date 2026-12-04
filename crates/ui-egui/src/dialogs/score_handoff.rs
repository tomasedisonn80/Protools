use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::TrackId;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ScoreHandoff {
    application: Option<PathBuf>,
    path: String,
    parts: Vec<Part>,
    prepared: Option<(PathBuf, Vec<TrackId>)>,
}

#[derive(Debug, Clone)]
struct Part {
    track: TrackId,
    name: String,
    included: bool,
}

impl ScoreHandoff {
    pub(super) fn new(engine: &Engine, application: Option<PathBuf>) -> Self {
        let session = engine.session();
        let selected = engine.header_tracks();
        let any_selected = session.tracks.iter().any(|track| track.kind.is_midi() && selected.contains(&track.id));
        let parts = session
            .tracks
            .iter()
            .filter(|track| track.kind.is_midi())
            .map(|track| Part { track: track.id, name: track.name.clone(), included: !any_selected || selected.contains(&track.id) })
            .collect();
        let dir = session.folder.clone().unwrap_or_else(|| super::files::default_dir().into());
        let stem = soundcraft_engine::io::sanitize_name(&session.name);
        let path = dir.join(stem).with_extension("musicxml").to_string_lossy().into_owned();
        Self { application, path, parts, prepared: None }
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui, enter: bool) -> bool {
        self.pick_paths(app, ui);
        if !self.parts.is_empty() {
            ui.label(text("Score Parts"));
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for part in &mut self.parts {
                    ui.checkbox(&mut part.included, &part.name);
                }
            });
        }
        let ready = self.application.is_some() && !self.path.trim().is_empty() && self.parts.iter().any(|part| part.included);
        let mut keep = true;
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new(text("Open in Notation App"))).clicked() || (ready && enter) {
                match self.deliver(app) {
                    Ok(()) => keep = false,
                    Err(error) => app.ui.status = crate::localized_format!("Could not open score in notation app: {}", error),
                }
            }
            if ui.button(text("Cancel")).clicked() {
                keep = false;
            }
        });
        keep
    }

    fn pick_paths(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(pick) = &app.services.pick_notation_companion
                && ui.button(text("Choose Notation App…")).clicked()
                && let Some(application) = pick()
            {
                self.application = Some(application);
            }
            if let Some(application) = &self.application {
                ui.label(application.to_string_lossy());
            }
        });
        ui.horizontal(|ui| {
            let field = ui.label(text("MusicXML File"));
            ui.add(TextEdit::singleline(&mut self.path).desired_width(300.0)).labelled_by(field.id);
            if let Some(pick) = &app.services.pick_save
                && ui.button(text("Browse…")).clicked()
                && let Some(path) = pick("file.prepare_score_handoff", Path::new(&self.path))
            {
                match super::unicode(&path) {
                    Ok(path) => self.path = path.into(),
                    Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                }
            }
        });
    }

    fn deliver(&mut self, app: &mut SoundApp) -> Result<(), String> {
        let application = self.application.as_deref().ok_or_else(|| text("Choose a notation app.").to_owned())?;
        soundcraft_engine::file_access::check_read(application)?;
        let output = PathBuf::from(self.path.trim());
        let output = if output.extension().is_some() { output } else { output.with_extension("musicxml") };
        if !output.is_absolute() {
            return Err(text("Choose an absolute MusicXML path.").to_owned());
        }
        let tracks: Vec<_> = self.parts.iter().filter(|part| part.included).map(|part| part.track).collect();
        if !self.prepared.as_ref().is_some_and(|(path, selected)| path == &output && selected == &tracks) {
            app.run("file.prepare_score_handoff", json!({"path":output,"tracks":tracks})).map_err(|error| error.to_string())?;
            self.prepared = Some((output.clone(), tracks));
        }
        let launch = app.services.launch_notation_companion.as_ref().ok_or_else(|| text("Notation app handoff is unavailable.").to_owned())?;
        launch(application, &output).map_err(|error| crate::localized_format!("MusicXML saved to {}. {}", output.display(), error))?;
        app.notation_companion = Some(application.to_owned());
        app.ui.status = crate::localized_format!("Opened score in notation app: {}", output.display());
        Ok(())
    }
}
