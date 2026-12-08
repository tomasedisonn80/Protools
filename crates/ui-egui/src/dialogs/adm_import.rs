use super::DialogCommand;
use crate::{SoundApp, localization::text, localized_format, widgets::named_text_field};
use serde_json::{Value, json};
use soundcraft_model::{TrackId, TrackKind};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default)]
pub struct AdmImport {
    path: String,
    preview: Option<Value>,
    programme: Option<String>,
    use_timestamp: bool,
    motion_only: bool,
    link_media: bool,
    targets: BTreeMap<u64, Option<TrackId>>,
    error: String,
}

impl AdmImport {
    pub(super) fn show(&mut self, app: &mut SoundApp, ui: &mut egui::Ui, enter: bool) -> Option<DialogCommand> {
        ui.horizontal(|ui| {
            let input = ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(340.0));
            if named_text_field(input, text("File path")).changed() {
                self.clear_preview();
            }
            if let Some(picker) = &app.services.pick_open
                && ui.button(text("Browse…")).clicked()
                && let Some(path) = picker("file.import_adm", &["wav", "bw64", "rf64"])
            {
                match super::unicode(&path) {
                    Ok(path) => {
                        self.path = path.to_owned();
                        self.inspect(app);
                    }
                    Err(error) => self.error = crate::localization::error_text(&error.to_string()),
                }
            }
        });
        let ready = self.preview.is_some();
        if ui.add_enabled(!self.path.trim().is_empty(), egui::Button::new(text("Inspect ADM Master"))).clicked()
            || (enter && !ready && !self.path.trim().is_empty())
        {
            self.inspect(app);
        }
        if !self.error.is_empty() {
            ui.label(&self.error);
        }
        if let Some(data) = &self.preview {
            let beds = data["beds"].as_u64().unwrap_or_default();
            let objects = data["objects"].as_u64().unwrap_or_default();
            let rate = data["sample_rate"].as_u64().unwrap_or_default();
            let frames = data["frames"].as_u64().unwrap_or_default();
            ui.label(localized_format!("Beds {beds} · Objects {objects}", beds = beds, objects = objects));
            ui.label(localized_format!("{rate} Hz · {frames} samples", rate = rate, frames = frames));
            if let Ok(profile) = serde_json::from_value::<soundcraft_model::renderer_monitor::Profile>(data["program_metadata"]["renderer"].clone()) {
                use soundcraft_model::renderer_monitor::Downmix;
                let mode = match profile.downmix {
                    Downmix::Itu => text("ITU stereo"),
                    Downmix::FrontPair => text("Front pair"),
                    Downmix::Binaural => text("Binaural"),
                };
                let [output, center, surround, height] = profile.trim_db;
                ui.label(localized_format!("Program downmix: {mode}", mode = mode));
                ui.label(localized_format!(
                    "Program trims (dB) · output {output} · center {center} · surround {surround} · height {height}",
                    output = output,
                    center = center,
                    surround = surround,
                    height = height
                ));
            } else if data["program_metadata_error"].is_string() {
                ui.label(text("Unsupported program metadata. Audio, beds and objects can still be imported."));
            }
            if let Some(sample) = data["time_reference"].as_u64() {
                ui.label(localized_format!("Broadcast start {} samples", sample));
                ui.checkbox(&mut self.use_timestamp, text("Use Broadcast Wave Timestamp"));
            }
            if let Some(rate) = data["timecode_rate"].as_str() {
                ui.label(localized_format!("Timecode rate {} fps", rate));
            }
            ui.checkbox(&mut self.motion_only, text("Apply Object Motion Only"));
            if !self.motion_only {
                ui.checkbox(&mut self.link_media, text("Link to Original ADM Master"));
                choose_programme(ui, data, &mut self.programme);
            }
            let selected = self.programme.as_deref().filter(|_| !self.motion_only);
            let objects =
                selected.and_then(|id| data["programmes"].as_array()?.iter().find(|programme| programme["id"] == id)?["objects"].as_array());
            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                if let Some(parts) = data["tracks"].as_array() {
                    for part in parts.iter().filter(|part| objects.is_none_or(|ids| ids.contains(&part["id"]))) {
                        let name = part["name"].as_str().unwrap_or_default();
                        let format = part["format"].as_str().unwrap_or_default();
                        let Some(index) = part["part"].as_u64() else { continue };
                        if self.motion_only && part["kind"] == "object" {
                            ui.horizontal(|ui| {
                                let label = ui.label(format!("{name} · {format}"));
                                let selected = self.targets.entry(index).or_default();
                                let session = app.engine.session();
                                let track = selected.and_then(|id| session.track(id)).map(|track| track.name.as_str());
                                egui::ComboBox::from_id_salt(("adm target", index))
                                    .selected_text(track.unwrap_or(text("Skip Object")))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(selected, None, text("Skip Object"));
                                        for track in
                                            session.tracks.iter().filter(|track| track.kind == TrackKind::Audio && track.format.label() == format)
                                        {
                                            ui.selectable_value(selected, Some(track.id), &track.name);
                                        }
                                    })
                                    .response
                                    .labelled_by(label.id);
                            });
                        } else if !self.motion_only {
                            ui.label(format!("{name} · {format}"));
                        }
                    }
                }
            });
        }
        let can_submit = self.preview.as_ref().is_some_and(|data| {
            if self.motion_only {
                self.targets.values().any(Option::is_some)
            } else {
                programme_choices(data).is_none_or(|choices| choices.len() <= 1 || self.programme.is_some())
            }
        });
        let action = if self.motion_only { "Apply Motion" } else { "Import" };
        if super::buttons_enabled(ui, action, enter && ready, can_submit) {
            let mut params = json!({"path":self.path.trim(),"use_timestamp":self.use_timestamp});
            let command = if self.motion_only {
                params["targets"] = json!(
                    self.targets.iter().filter_map(|(part, track)| track.map(|track| json!({"part": part, "track":track}))).collect::<Vec<_>>()
                );
                "file.apply_adm_motion"
            } else {
                params["link_media"] = json!(self.link_media);
                if let Some(programme) = &self.programme {
                    params["programme"] = json!(programme);
                }
                "file.import_adm"
            };
            return Some((command.into(), params));
        }
        None
    }

    fn inspect(&mut self, app: &mut SoundApp) {
        self.clear_preview();
        match app.run("file.preview_adm", json!({"path":self.path.trim()})) {
            Ok(preview) => self.preview = Some(preview),
            Err(error) => self.error = error,
        }
    }

    fn clear_preview(&mut self) {
        self.preview = None;
        self.programme = None;
        self.use_timestamp = false;
        self.motion_only = false;
        self.link_media = false;
        self.targets.clear();
        self.error.clear();
    }
}

fn programme_choices(preview: &Value) -> Option<&[Value]> {
    preview.get("programmes")?.as_array().map(Vec::as_slice)
}

fn programme_label(programme: &Value) -> String {
    let name = programme["name"].as_str().or_else(|| programme["id"].as_str()).unwrap_or_default();
    programme["language"].as_str().map_or_else(|| name.to_owned(), |language| format!("{name} · {language}"))
}

fn choose_programme(ui: &mut egui::Ui, preview: &Value, selected: &mut Option<String>) {
    let Some(programmes) = programme_choices(preview).filter(|programmes| programmes.len() > 1) else { return };
    let label = selected
        .as_deref()
        .and_then(|id| programmes.iter().find(|programme| programme["id"] == id))
        .map_or_else(|| text("Choose ADM programme").to_owned(), programme_label);
    egui::ComboBox::from_label(text("ADM programme")).selected_text(label).show_ui(ui, |ui| {
        for programme in programmes {
            if let Some(id) = programme["id"].as_str() {
                ui.selectable_value(selected, Some(id.to_owned()), programme_label(programme));
            }
        }
    });
}
