use crate::{SoundApp, localization::text};
use serde_json::{Value, json};

pub(crate) const COMMAND: &str = "ui.session_import_profile";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionImportAttribute {
    Clips,
    Comments,
    Inserts,
}

pub(crate) fn command(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    let action = params.get("action").map(|value| value.as_str().ok_or("Choose a profile action")).transpose()?.unwrap_or("list");
    if action == "list" {
        return Ok(json!({"profiles": app.ui.session_import_profiles}));
    }
    let name = params.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).ok_or("Enter an import profile name")?;
    match action {
        "load" => {
            let attributes = app.ui.session_import_profiles.get(name).ok_or("The import profile was not found")?;
            Ok(json!({"name": name, "attributes": attributes}))
        }
        "save" => {
            let attributes = params.get("attributes").ok_or("Choose at least one track attribute")?;
            let mut attributes: Vec<SessionImportAttribute> = serde_json::from_value(attributes.clone()).map_err(|_| "Invalid track attributes")?;
            attributes.sort_unstable();
            attributes.dedup();
            save(app, name, &attributes, params.get("replace").and_then(Value::as_bool).unwrap_or(false))?;
            Ok(json!({"name": name, "attributes": attributes}))
        }
        _ => Err("Profile action must be list, load or save".into()),
    }
}

fn save(app: &mut SoundApp, name: &str, attributes: &[SessionImportAttribute], replace: bool) -> Result<(), String> {
    if name.chars().any(char::is_control) {
        return Err("Use a printable import profile name".into());
    }
    if attributes.is_empty() {
        return Err("Choose at least one track attribute".into());
    }
    let profiles = &mut app.ui.session_import_profiles;
    if profiles.contains_key(name) && !replace {
        return Err("An import profile already has that name".into());
    }
    profiles.insert(name.to_owned(), attributes.to_vec());
    app.recent_changed = true;
    Ok(())
}

pub(super) fn choose(app: &SoundApp, ui: &mut egui::Ui, name: &mut String) -> Option<Vec<SessionImportAttribute>> {
    let profiles = &app.ui.session_import_profiles;
    if profiles.is_empty() {
        return None;
    }
    let mut recalled = None;
    let label = if profiles.contains_key(name.as_str()) { name.as_str() } else { text("Choose a profile…") };
    egui::ComboBox::from_label(text("Saved import profiles")).selected_text(label).show_ui(ui, |ui| {
        for (profile, attributes) in profiles {
            if ui.selectable_label(profile.as_str() == name.as_str(), profile).clicked() {
                name.clone_from(profile);
                recalled = Some(attributes.clone());
            }
        }
    });
    recalled
}

pub(super) fn save_control(app: &mut SoundApp, ui: &mut egui::Ui, name: &mut String, attributes: &[SessionImportAttribute]) {
    let label = text("Import profile name");
    ui.label(label);
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(name).desired_width(230.0)), label);
        let name = name.trim();
        let replace = app.ui.session_import_profiles.contains_key(name);
        let action = text(if replace { "Update Profile" } else { "Save Profile" });
        if ui.add_enabled(!name.is_empty() && !attributes.is_empty(), egui::Button::new(action)).clicked() {
            match app.run(COMMAND, json!({"action": "save", "name": name, "attributes": attributes, "replace": replace})) {
                Ok(_) => app.ui.status = text("Import profile saved").to_owned(),
                Err(error) => app.ui.status = crate::localization::error_text(&error),
            }
        }
    });
}
