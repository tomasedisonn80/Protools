use crate::SoundApp;
use crate::localization::{error_text, text};
use egui::{ComboBox, TextEdit, Ui};
use serde_json::json;
use soundcraft_engine::cmd::{MidiStudioProfile, midi_studio_profiles};

#[derive(Debug, Default, Clone)]
pub struct StudioDraft {
    previous: Option<String>,
    alias: String,
    port: String,
    channel: Option<u8>,
}

impl StudioDraft {
    fn load(&mut self, profile: &MidiStudioProfile) {
        self.previous = Some(profile.alias.clone());
        self.alias.clone_from(&profile.alias);
        self.port.clone_from(&profile.port);
        self.channel = profile.channel;
    }

    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut Ui) -> bool {
        let profiles = midi_studio_profiles(app.engine.session());
        ComboBox::from_label(text("MIDI Input Profiles")).selected_text(self.previous.as_deref().unwrap_or(text("New MIDI Profile"))).show_ui(
            ui,
            |ui| {
                if ui.selectable_label(self.previous.is_none(), text("New MIDI Profile")).clicked() {
                    *self = Self::default();
                }
                for profile in &profiles {
                    if ui.selectable_label(self.previous.as_deref() == Some(&profile.alias), &profile.alias).clicked() {
                        self.load(profile);
                    }
                }
            },
        );

        let alias = text("MIDI Profile Name");
        ui.label(alias);
        crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.alias).desired_width(290.0)), alias);

        let port = text("Bound MIDI Input Port");
        ui.label(port);
        ui.horizontal(|ui| {
            crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.port).desired_width(240.0)), port);
            let name = text("Available MIDI Inputs");
            ComboBox::from_id_salt("midi_studio_port_picker")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for input in app.midi_inputs.iter().flat_map(|inputs| inputs.ports()) {
                        ui.selectable_value(&mut self.port, input.name.clone(), &input.name);
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), name));
        });
        ComboBox::from_label(text("Profile Channel"))
            .selected_text(self.channel.map_or_else(|| text("All").to_string(), |channel| channel.to_string()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.channel, None, text("All"));
                for number in 1..=16 {
                    ui.selectable_value(&mut self.channel, Some(number), number.to_string());
                }
            });

        let mut close = false;
        ui.horizontal(|ui| {
            let valid = !self.alias.trim().is_empty() && !self.port.trim().is_empty();
            if ui.add_enabled(valid, egui::Button::new(text("Save MIDI Profile"))).clicked() {
                self.save(app);
            }
            if ui.add_enabled(self.previous.is_some(), egui::Button::new(text("Remove MIDI Profile"))).clicked()
                && let Some(alias) = &self.previous
            {
                match app.run("setup.midi_studio_remove_profile", json!({"alias": alias})) {
                    Ok(_) => *self = Self::default(),
                    Err(error) => app.ui.status = error_text(&error.to_string()),
                }
            }
            close = ui.button(text("Close")).clicked();
        });
        !close
    }

    fn save(&mut self, app: &mut SoundApp) {
        let profile = MidiStudioProfile { alias: self.alias.trim().to_owned(), port: self.port.clone(), channel: self.channel };
        let mut params = json!({"profile": profile});
        if let Some(previous) = &self.previous {
            params["previous_alias"] = json!(previous);
        }
        match app.run("setup.midi_studio_save_profile", params) {
            Ok(_) => self.load(&profile),
            Err(error) => app.ui.status = error_text(&error.to_string()),
        }
    }
}
