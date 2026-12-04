use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_engine::shared_project::{Revision, current_cache_status, list_revisions};
use soundcraft_model::TrackId;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct SharedProjectVersions {
    cache: Option<(PathBuf, String)>,
    active: Option<String>,
    name: String,
    note: String,
    editing_note: Option<(String, String)>,
    renaming: Option<(String, String)>,
    revisions: Vec<Revision>,
    problem: Option<String>,
    selection: Option<RevisionSelection>,
}

#[derive(Debug, Clone)]
struct RevisionSelection {
    revision: String,
    tracks: Vec<VersionTrack>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct VersionTrack {
    id: TrackId,
    name: String,
    #[serde(skip)]
    selected: bool,
}

impl SharedProjectVersions {
    pub(super) fn new(engine: &Engine) -> Self {
        let mut form = Self {
            cache: None,
            active: None,
            name: String::new(),
            note: String::new(),
            editing_note: None,
            renaming: None,
            revisions: Vec::new(),
            problem: None,
            selection: None,
        };
        match current_cache_status(engine) {
            Ok(Some(status)) => {
                if let Some(root) = status.working_path.as_deref().and_then(|path| path.ancestors().nth(3)) {
                    form.cache = Some((root.to_owned(), status.entry.id));
                    form.active = status.revision_id;
                    form.refresh();
                }
            }
            Ok(None) => {}
            Err(error) => form.problem = Some(crate::localization::error_text(&error.to_string())),
        }
        form
    }

    fn refresh(&mut self) {
        if let Some((root, id)) = &self.cache {
            match list_revisions(root, id) {
                Ok(revisions) => {
                    self.revisions = revisions;
                    self.problem = None;
                }
                Err(error) => {
                    self.revisions.clear();
                    self.problem = Some(crate::localization::error_text(&error.to_string()));
                }
            }
        }
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> (bool, Option<(String, Value)>) {
        if self.selection.is_some() {
            return self.import_form(ui);
        }
        if self.renaming.is_some() {
            return (self.rename_form(app, ui), None);
        }
        if self.cache.is_none() {
            ui.label(text("Open a shared project to manage its versions."));
        }
        if let Some(problem) = &self.problem {
            ui.label(problem);
        }
        self.save_form(app, ui);
        let mut restore = None;
        let mut edit_note = None;
        let mut renaming = None;
        let mut inspect = None;
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            for revision in &self.revisions {
                ui.push_id(&revision.id, |ui| {
                    ui.horizontal(|ui| {
                        let label = crate::localized_format!("Restore {}", revision.name);
                        if ui.button(label).clicked() {
                            restore = Some(revision.id.clone());
                        }
                        if ui.button(crate::localized_format!("Import Tracks from {}", revision.name)).clicked() {
                            inspect = Some(revision.id.clone());
                        }
                        if self.active.as_deref() == Some(&revision.id) {
                            ui.label(text("Active Version"));
                        }
                        if ui.button(crate::localized_format!("Rename {}", revision.name)).clicked() {
                            renaming = Some((revision.id.clone(), revision.name.clone()));
                        }
                        let label = crate::localized_format!("Edit note for {}", revision.name);
                        if ui.button(label).clicked() {
                            edit_note = Some((revision.id.clone(), revision.note.clone()));
                        }
                    });
                    if !revision.note.is_empty() {
                        ui.label(&revision.note);
                    }
                });
            }
        });
        if let (Some(revision), Some((root, id))) = (restore, &self.cache) {
            return (false, Some(("shared_project.restore_revision".into(), json!({"cache_root":root,"id":id,"revision":revision}))));
        }
        if renaming.is_some() {
            self.renaming = renaming;
            self.problem = None;
        }
        if edit_note.is_some() {
            self.editing_note = edit_note;
        }
        self.edit_note_form(app, ui);
        if let (Some(revision), Some((root, id))) = (inspect, &self.cache) {
            match app.run("shared_project.inspect_revision", json!({"cache_root":root,"id":id,"revision":revision})) {
                Ok(mut value) => match serde_json::from_value(value["tracks"].take()) {
                    Ok(tracks) => {
                        self.problem = None;
                        self.selection = Some(RevisionSelection { revision, tracks });
                    }
                    Err(error) => self.problem = Some(error.to_string()),
                },
                Err(error) => self.problem = Some(crate::localization::error_text(&error)),
            }
        }
        (!ui.button(text("Close")).clicked(), None)
    }

    fn import_form(&mut self, ui: &mut Ui) -> (bool, Option<(String, Value)>) {
        let (Some(selection), Some((root, id))) = (&mut self.selection, &self.cache) else { return (true, None) };
        ui.label(text("Choose tracks to copy into this session."));
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            for track in &mut selection.tracks {
                ui.push_id(track.id.0, |ui| ui.checkbox(&mut track.selected, &track.name));
            }
        });
        let tracks: Vec<_> = selection.tracks.iter().filter(|track| track.selected).map(|track| track.id).collect();
        if ui.add_enabled(!tracks.is_empty(), egui::Button::new(text("Import Selected Tracks"))).clicked() {
            return (
                false,
                Some((
                    "shared_project.import_revision_tracks".into(),
                    json!({"cache_root":root,"id":id,"revision":selection.revision,"tracks":tracks}),
                )),
            );
        }
        if ui.button(text("Back")).clicked() {
            self.selection = None;
        }
        (!ui.button(text("Close")).clicked(), None)
    }

    fn save_form(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        let Some((root, id)) = self.cache.clone() else { return };
        let label = text("Version Name");
        crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.name).hint_text(label).desired_width(225.0)), label);
        note_field(ui, "Version Note", &mut self.note);
        let enabled = !self.name.trim().is_empty();
        if ui.add_enabled(enabled, egui::Button::new(text("Save Named Version"))).clicked() {
            match app.run("shared_project.save_revision", json!({"cache_root":root,"id":id,"name":self.name.trim(),"note":self.note})) {
                Ok(value) => {
                    if let Some(name) = value["revision"]["name"].as_str() {
                        app.ui.status = crate::localized_format!("Saved version {}", name);
                    }
                    self.name.clear();
                    self.note.clear();
                    self.refresh();
                }
                Err(error) => self.problem = Some(crate::localization::error_text(&error)),
            }
        }
    }

    fn rename_form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> bool {
        let (Some((root, project)), Some((revision, name))) = (&self.cache, &mut self.renaming) else { return true };
        if let Some(problem) = &self.problem {
            ui.label(problem);
        }
        let label = text("Version Name");
        crate::widgets::named_text_field(ui.add(TextEdit::singleline(name).char_limit(96).desired_width(260.0)), label);
        let submit = ui.add_enabled(!name.trim().is_empty(), egui::Button::new(text("Save Version Name"))).clicked();
        if submit {
            match app.run("shared_project.rename_revision", json!({"cache_root":root,"id":project,"revision":revision,"name":name.trim()})) {
                Ok(value) => {
                    app.ui.status = crate::localized_format!("Renamed version to {}", value["revision"]["name"].as_str().unwrap_or_default());
                    self.renaming = None;
                    self.refresh();
                }
                Err(error) => self.problem = Some(crate::localization::error_text(&error)),
            }
        }
        if ui.button(text("Cancel")).clicked() {
            self.renaming = None;
            self.problem = None;
        }
        true
    }

    fn edit_note_form(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        let (Some((root, project)), Some((revision, note))) = (&self.cache, &mut self.editing_note) else { return };
        let Some(name) = self.revisions.iter().find(|record| &record.id == revision).map(|record| record.name.as_str()) else { return };
        ui.label(crate::localized_format!("Editing note for {name}", name = name));
        note_field(ui, "Edit Version Note", note);
        let (save, cancel) =
            ui.horizontal(|ui| (ui.button(text("Save Version Note")).clicked(), ui.button(text("Cancel Note Edit")).clicked())).inner;
        if save {
            match app.run("shared_project.set_revision_note", json!({"cache_root":root,"id":project,"revision":revision,"note":note})) {
                Ok(_) => {
                    app.ui.status = text("Version note saved.").into();
                    self.editing_note = None;
                    self.refresh();
                }
                Err(error) => self.problem = Some(crate::localization::error_text(&error)),
            }
        } else if cancel {
            self.editing_note = None;
        }
    }
}

fn note_field(ui: &mut Ui, label: &'static str, note: &mut String) {
    let label = ui.label(text(label));
    ui.add(TextEdit::multiline(note).desired_rows(2).desired_width(330.0).char_limit(2_048)).labelled_by(label.id);
}
