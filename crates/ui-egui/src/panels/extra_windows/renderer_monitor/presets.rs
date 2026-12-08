use super::{Profile, SoundApp, Ui, json, text};
use soundcraft_model::renderer_monitor::Preset;
use std::path::Path;

const EXPORT: &str = "file.export_renderer_preset";
const IMPORT: &str = "file.import_renderer_preset";

pub(super) fn controls(app: &mut SoundApp, ui: &mut Ui) {
    ui.collapsing(text("Renderer Presets"), |ui| {
        let id = ui.scope_id().with("renderer preset name");
        let mut name = ui.data(|data| data.get_temp::<String>(id)).unwrap_or_default();
        egui::ComboBox::from_label(text("Saved Presets"))
            .selected_text(if app.ui.renderer_monitor_presets.contains_key(&name) { name.as_str() } else { text("Choose a Preset") })
            .show_ui(ui, |ui| {
                for saved in app.ui.renderer_monitor_presets.keys() {
                    ui.selectable_value(&mut name, saved.clone(), saved);
                }
            });
        ui.horizontal(|ui| {
            let label = ui.label(text("Preset Name"));
            ui.text_edit_singleline(&mut name).labelled_by(label.id);
        });
        ui.horizontal_wrapped(|ui| {
            let key = name.trim();
            let saved = app.ui.renderer_monitor_presets.get(key).copied();
            let save_label = text(if saved.is_some() { "Replace Preset" } else { "Save Preset" });
            if ui.add_enabled(Preset::valid_name(key), egui::Button::new(save_label)).clicked() {
                let profile = Profile::read(&app.engine.session().edit);
                store(app, key.to_owned(), profile);
            }
            if ui.add_enabled(saved.is_some(), egui::Button::new(text("Recall Preset"))).clicked()
                && let Some(profile) = saved
            {
                let _ = app.run("setup.renderer_monitor", json!({"profile":profile}));
            }
            if let Some(path) = choose_export(app, ui, saved.is_some())
                && let Some(profile) = saved
                && let Err(error) = export(&path, Preset { version: Preset::VERSION, name: key.to_owned(), profile })
            {
                app.ui.status = crate::localization::error_text(&error);
            }
        });
        if ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(text("Import Preset…"))).clicked()
            && let Some(path) = app.services.pick_open.as_ref().and_then(|pick| pick(IMPORT, &["json"]))
        {
            match import(app, &path) {
                Ok(imported) => name = imported,
                Err(error) => app.ui.status = crate::localization::error_text(&error),
            }
        }
        ui.data_mut(|data| data.insert_temp(id, name));
    });
}

fn choose_export(app: &SoundApp, ui: &mut Ui, saved: bool) -> Option<std::path::PathBuf> {
    if ui.add_enabled(saved && app.services.pick_save.is_some(), egui::Button::new(text("Export Preset…"))).clicked() {
        app.services.pick_save.as_ref().and_then(|pick| pick(EXPORT, Path::new("Renderer Preset.json")))
    } else {
        None
    }
}

fn store(app: &mut SoundApp, name: String, profile: Profile) {
    app.recent_changed |= app.ui.renderer_monitor_presets.insert(name, profile) != Some(profile);
}

fn export(path: &Path, preset: Preset) -> Result<(), String> {
    let path = crate::dialogs::unicode(path).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(&preset).map_err(|error| error.to_string())?;
    soundcraft_engine::io::write_file(&path, &bytes).map_err(|error| error.to_string())
}

fn import(app: &mut SoundApp, path: &Path) -> Result<String, String> {
    let bytes = soundcraft_engine::io::read_text(path).map_err(|error| error.to_string())?;
    let preset: Preset = serde_json::from_str(&bytes).map_err(|error| error.to_string())?;
    if !preset.is_valid() {
        return Err(text("Invalid renderer preset").to_owned());
    }
    if app.ui.renderer_monitor_presets.get(&preset.name).is_some_and(|saved| *saved != preset.profile) {
        return Err(text("A different renderer preset already has that name").to_owned());
    }
    store(app, preset.name.clone(), preset.profile);
    Ok(preset.name)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui::{Event, Role};
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::renderer_monitor::Downmix;
    use std::cell::RefCell;

    fn view(app: SoundApp) -> Harness<'static, SoundApp> {
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_200.0, 750.0))
            .build_ui_state(|ui, app| controls(app, ui), app);
        h.run_steps(2);
        h.get_by_label("Renderer Presets").click();
        h.run_steps(4);
        h
    }

    #[test]
    fn two_named_renderer_presets_export_and_recall_in_an_independent_session() {
        let first = Profile { downmix: Downmix::Itu, trim_db: [0.0, -6.0206, 0.0, 0.0] };
        let second = Profile { downmix: Downmix::FrontPair, trim_db: [-6.0206, 0.0, 0.0, 0.0] };
        let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Renderer-Presets").unwrap();
        let files = [dir.join("review.json"), dir.join("front.json")];
        let paths = RefCell::new(files.clone().into_iter());
        let outgoing = crate::Services { pick_save: Some(Box::new(move |_, _| paths.borrow_mut().next())), ..Default::default() };
        let app = SoundApp::new(soundcraft_engine::Engine::default(), None, outgoing);
        let mut h = view(app);
        for (name, profile, path) in [("Review Room", first, &files[0]), ("Front Speakers", second, &files[1])] {
            h.state_mut().run("setup.renderer_monitor", json!({"profile":profile})).unwrap();
            h.get_by_role_and_label(Role::TextInput, "Preset Name").focus();
            h.run_steps(2);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.step();
            h.event(Event::Text(name.to_owned()));
            h.run_steps(3);
            h.get_by_label("Save Preset").click();
            h.run_steps(3);
            h.get_by_label("Export Preset…").click();
            h.run_steps(3);
            let data = soundcraft_engine::io::read_text(path).unwrap();
            let written: Preset = serde_json::from_str(&data).unwrap();
            assert!(written.is_valid());
            assert_eq!((written.name.as_str(), written.profile), (name, profile));
        }
        assert_eq!(h.state().ui.renderer_monitor_presets.len(), 2);
        assert!(h.state_mut().take_recent_changed());
        let incoming = RefCell::new(files.into_iter());
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| incoming.borrow_mut().next())), ..Default::default() };
        let mut new = view(SoundApp::new(soundcraft_engine::Engine::default(), None, services));
        for profile in [first, second] {
            let previous = Profile::read(&new.state().engine.session().edit);
            new.get_by_label("Import Preset…").click();
            new.run_steps(3);
            assert_eq!(Profile::read(&new.state().engine.session().edit), previous);
            new.get_by_label("Recall Preset").click();
            new.run_steps(3);
            assert_eq!(Profile::read(&new.state().engine.session().edit), profile);
        }
        new.get_by_role_and_label(Role::ComboBox, "Saved Presets").click();
        new.run_steps(3);
        new.get_by_label("Review Room").click_accesskit();
        new.run_steps(3);
        new.get_by_label("Recall Preset").click();
        new.run_steps(3);
        assert_eq!(Profile::read(&new.state().engine.session().edit), first);
        assert_eq!(new.state().ui.renderer_monitor_default, Profile::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
