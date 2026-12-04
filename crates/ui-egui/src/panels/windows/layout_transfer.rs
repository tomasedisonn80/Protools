use super::LayoutScope;
use crate::{SoundApp, UiState, localization};
use serde_json::{Value, json};
use soundcraft_engine::window_layouts::{self, WindowConfiguration};
use std::path::Path;

const PORTABLE: &str = "portable_layout";
const SHARED_FIELDS: &[&str] = &[
    "window",
    "mix_separate",
    "show_transport",
    "show_big_counter",
    "show_session_info",
    "show_audio_health",
    "show_loudness",
    "show_midi_editor",
    "show_automation",
    "show_color_palette",
    "show_clip_effects",
    "show_video",
    "show_video_universe",
    "video_always_on_top",
    "video_stretch_picture",
    "video_timecode_style",
];

/// Persist the layout fields without application settings or donor track IDs.
fn portable(saved: &Value) -> Result<Value, String> {
    let scope = LayoutScope::parse(saved.get("layout_scope"))?;
    let mut fields = saved.as_object().ok_or("Invalid window configuration.")?.clone();
    let original_fields = |key: &str| match scope {
        LayoutScope::All => LayoutScope::Edit.fields().contains(&key) || LayoutScope::Mix.fields().contains(&key) || SHARED_FIELDS.contains(&key),
        _ => scope.fields().contains(&key),
    };
    fields.retain(|key, _| matches!(key.as_str(), "layout_scope" | "docking_version") || original_fields(key));
    fields.insert(PORTABLE.into(), Value::Bool(true));
    Ok(Value::Object(fields))
}

pub(crate) fn portable_configurations(ui: &UiState) -> Vec<WindowConfiguration> {
    ui.configurations
        .iter()
        .filter_map(|(name, saved)| portable(saved).ok().map(|layout| WindowConfiguration { name: name.clone(), layout }))
        .collect()
}

/// Start from the recipient's preferences when a portable layout has omitted those fields.
pub(super) fn for_recall(ui: &UiState, saved: &Value, scope: LayoutScope) -> Result<Value, String> {
    if scope != LayoutScope::All || saved[PORTABLE] != true {
        return Ok(saved.clone());
    }
    let mut merged = serde_json::to_value(ui).map_err(|error| error.to_string())?;
    if let (Some(merged), Some(layout)) = (merged.as_object_mut(), portable(saved)?.as_object()) {
        merged.extend(layout.clone());
    }
    Ok(merged)
}

#[derive(Default)]
pub(super) struct Import {
    open: bool,
    path: String,
    layouts: Vec<WindowConfiguration>,
    selected: usize,
    error: Option<String>,
}

pub(super) fn command(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    let Some(path) = params.get("path").and_then(Value::as_str) else {
        app.ui.show_configurations = true;
        app.layout_history.import.open = true;
        return Ok(json!({"visible": true}));
    };
    let layouts = window_layouts::read(Path::new(path)).map_err(|error| error.to_string())?;
    let chosen = match params.get("name").and_then(Value::as_str) {
        Some(name) => layouts.into_iter().find(|entry| entry.name == name).ok_or_else(|| format!("No window configuration named {name}."))?,
        None if layouts.len() == 1 => layouts.into_iter().next().ok_or("The session has no window configurations.")?,
        None => return Err("Choose a named window configuration from the session.".into()),
    };
    insert(app, chosen)
}

fn insert(app: &mut SoundApp, entry: WindowConfiguration) -> Result<Value, String> {
    let layout = portable(&entry.layout)?;
    let mut name = entry.name.trim().to_owned();
    if name.is_empty() {
        return Err(localization::text("The donor configuration has no name.").into());
    }
    if app.ui.configurations.iter().any(|(existing, _)| existing == &name) {
        let base = name.clone();
        for index in 2..=app.ui.configurations.len() + 2 {
            name = format!("{base} ({index})");
            if app.ui.configurations.iter().all(|(existing, _)| existing != &name) {
                break;
            }
        }
    }
    let index = app.ui.configurations.len();
    app.ui.configurations.push((name.clone(), layout));
    Ok(json!({"index": index, "name": name}))
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    let mut import = std::mem::take(&mut app.layout_history.import);
    if ui.button(localization::text("Import from Session…")).clicked() {
        import.open = !import.open;
    }
    if import.open {
        import_form(app, ui, &mut import);
    }
    app.layout_history.import = import;
}

fn import_form(app: &mut SoundApp, ui: &mut egui::Ui, import: &mut Import) {
    let mut read = false;
    ui.horizontal(|ui| {
        let path = ui.text_edit_singleline(&mut import.path);
        if path.changed() {
            import.layouts.clear();
            import.error = None;
        }
        crate::widgets::named_text_field(path, localization::text("Donor session path"));
        if ui.button(localization::text("Browse…")).clicked()
            && let Some(path) = app.services.pick_open.as_ref().and_then(|pick| pick("window.config_import", &["scraft"]))
            && let Some(path) = path.to_str()
        {
            import.path = path.to_owned();
            read = true;
        }
        read |= ui.button(localization::text("Read Configurations")).clicked();
    });
    if read {
        import.load();
    }
    if let Some(entry) = import.layouts.get(import.selected) {
        egui::ComboBox::from_label(localization::text("Donor configuration")).selected_text(&entry.name).show_ui(ui, |ui| {
            for (index, entry) in import.layouts.iter().enumerate() {
                ui.selectable_value(&mut import.selected, index, &entry.name);
            }
        });
        if ui.button(localization::text("Import Configuration")).clicked()
            && let Some(entry) = import.layouts.get(import.selected).cloned()
        {
            match insert(app, entry) {
                Ok(_) => import.open = false,
                Err(error) => import.error = Some(error),
            }
        }
    }
    if let Some(error) = &import.error {
        ui.label(localization::error_text(error));
    }
}

impl Import {
    fn load(&mut self) {
        self.error = None;
        self.layouts.clear();
        self.selected = 0;
        match window_layouts::read(Path::new(self.path.trim())) {
            Ok(layouts) if layouts.is_empty() => self.error = Some(localization::text("The session has no window configurations.").into()),
            Ok(layouts) => self.layouts = layouts,
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn a_named_donor_configuration_imports_and_recalls_without_changing_the_recipient_project() {
        let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-donor-layout").unwrap();
        let donor_path = dir.join("Layout donor.scraft");
        let mut donor = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        donor.ui.narrow_mix = true;
        donor.ui.mix_views = vec!["io".into(), "comments".into()];
        donor.run("window.config_new", json!({"scope": "mix", "name": "Dialogue mix"})).unwrap();
        donor.ui.narrow_mix = false;
        donor.run("window.config_new", json!({"scope": "mix", "name": "Wide mix"})).unwrap();
        donor.run("session.save_as", json!({"path": donor_path})).unwrap();
        let records = window_layouts::read(&donor_path).unwrap();
        assert_eq!(records.len(), 2);
        assert!(records[0].layout.get("configurations").is_none());
        assert!(records[0].layout.get("audio").is_none());
        assert!(records[0].layout.get("docking").is_none());

        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("track.new", &json!({"name": "Different recipient track"})).unwrap();
        let session = engine.session_mut();
        let bus = session.add_bus("Recipient route", soundcraft_model::ChannelFormat::Stereo);
        session.tracks[0].mixer.output = soundcraft_model::Route::Bus(bus);
        let before = engine.session_arc();
        let revision = engine.revision;
        let undo = engine.undo_history();
        let picked = donor_path.clone();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut recipient = SoundApp::new(engine, None, services);
        recipient.ui.edit_views = vec!["color".into()];
        crate::menus::invoke_menu(&mut recipient, "window.config_import", "Window > Configurations > Import from Session…");
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(900.0, 600.0))
            .build_ui_state(|ui, app| super::super::configurations(app, ui.ctx()), recipient);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(3);
        h.get_by_label("Import Configuration").click();
        h.run_steps(3);
        assert_eq!(h.state().ui.configurations.len(), 1);
        assert_eq!(h.state().ui.configurations[0].0, "Dialogue mix");
        assert!(!h.state().ui.narrow_mix);
        h.get_by_label("1  Dialogue mix").click();
        h.run_steps(2);
        let app = h.state();
        assert!(app.ui.narrow_mix);
        assert_eq!(app.ui.mix_views, ["io", "comments"]);
        assert_eq!(app.ui.edit_views, ["color"]);
        assert!(std::sync::Arc::ptr_eq(&app.engine.session_arc(), &before));
        assert_eq!(app.engine.revision, revision);
        assert_eq!(app.engine.undo_history(), undo);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
