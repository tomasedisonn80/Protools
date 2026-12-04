use super::DialogCommand;
use crate::{SoundApp, localization::text, localized_format, widgets::named_text_field};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct AdmImport {
    path: String,
    preview: Option<Value>,
    use_timestamp: bool,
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
                && let Some(path) = picker("Import ADM Master", &["wav", "bw64", "rf64"])
            {
                self.path = path.to_string_lossy().into_owned();
                self.inspect(app);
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
            ui.label(localized_format!("Beds {beds} · Objects {objects}"));
            ui.label(localized_format!("{rate} Hz · {frames} samples"));
            if let Some(sample) = data["time_reference"].as_u64() {
                ui.label(localized_format!("Broadcast start {} samples", sample));
                ui.checkbox(&mut self.use_timestamp, text("Use Broadcast Wave Timestamp"));
            }
            if let Some(rate) = data["timecode_rate"].as_str() {
                ui.label(localized_format!("Timecode rate {} fps", rate));
            }
            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                if let Some(parts) = data["tracks"].as_array() {
                    for part in parts {
                        let name = part["name"].as_str().unwrap_or_default();
                        let format = part["format"].as_str().unwrap_or_default();
                        ui.label(format!("{name} · {format}"));
                    }
                }
            });
        }
        if ui.add_enabled(self.preview.is_some(), egui::Button::new(text("Import"))).clicked() || (enter && ready) {
            return Some(("file.import_adm".into(), json!({"path":self.path.trim(),"use_timestamp":self.use_timestamp})));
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
        self.use_timestamp = false;
        self.error.clear();
    }
}
