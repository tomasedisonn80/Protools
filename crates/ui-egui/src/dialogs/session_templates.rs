use crate::{SoundApp, localization::text};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn save_in_category(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    if cfg!(target_arch = "wasm32") {
        return Err("Template categories require access to the desktop filesystem".into());
    }
    let category =
        params.get("category").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).ok_or("Enter a template category")?;
    let path = params.get("path").and_then(Value::as_str).filter(|path| !path.is_empty()).ok_or("Enter a template file path")?;
    let absolute = std::path::absolute(path).map_err(|error| error.to_string())?;
    let mut args = params.clone();
    args["path"] = json!(super::unicode(&absolute).map_err(|error| error.to_string())?);
    let mut saved = app.run("session.save_template", args)?;
    let path = saved["path"].as_str().ok_or("The session template has no file path")?;
    // A template can be moved to a new category by saving it there. The file itself stays where
    // the user saved it and there is only one entry for that path.
    for files in app.ui.session_templates.values_mut() {
        files.retain(|file| file != path);
    }
    app.ui.session_templates.retain(|_, files| !files.is_empty());
    let files = app.ui.session_templates.entry(category.into()).or_default();
    files.push(path.into());
    files.sort();
    app.recent_changed = true;
    saved["category"] = json!(category);
    Ok(saved)
}

pub(super) fn category_control(app: &SoundApp, ui: &mut egui::Ui, category: &mut String) {
    let label = text("Category (optional)");
    ui.label(label);
    crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(category).desired_width(280.0)), label);
    if !app.ui.session_templates.is_empty() {
        egui::ComboBox::from_label(text("Existing categories")).selected_text(text("Choose category…")).show_ui(ui, |ui| {
            for name in app.ui.session_templates.keys() {
                ui.selectable_value(category, name.clone(), name);
            }
        });
    }
}

pub(super) fn choose(app: &mut SoundApp, ui: &mut egui::Ui, path: &mut String, category: &mut Option<String>) {
    if !app.ui.session_templates.is_empty() {
        egui::ComboBox::from_label(text("Template category")).selected_text(category.as_deref().unwrap_or_else(|| text("Choose category…"))).show_ui(
            ui,
            |ui| {
                for name in app.ui.session_templates.keys() {
                    ui.selectable_value(category, Some(name.clone()), name);
                }
            },
        );
        if let Some(files) = category.as_ref().and_then(|name| app.ui.session_templates.get(name)) {
            let selected = if files.contains(path) { template_name(path) } else { text("Choose saved template…") };
            egui::ComboBox::from_label(text("Saved templates")).selected_text(selected).show_ui(ui, |ui| {
                for file in files {
                    ui.selectable_value(path, file.clone(), template_name(file)).on_hover_text(file);
                }
            });
        }
    }
    let label = text("Template file (optional)");
    ui.label(label);
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(path).desired_width(280.0)), label);
        if let Some(pick) = &app.services.pick_open
            && ui.button(text("Browse templates…")).clicked()
            && let Some(template) = pick("session.open", &[soundcraft_model::SESSION_EXTENSION])
        {
            match super::unicode(&template) {
                Ok(template) => *path = template.into(),
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    });
}

fn template_name(path: &str) -> &str {
    Path::new(path).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or(path)
}
