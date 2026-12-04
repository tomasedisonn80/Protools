use crate::SoundApp;
use crate::localization::text;
use egui::{ComboBox, DragValue, TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_model::{MidiExternalMonitor, Session, midi_external_monitor};

#[derive(Debug, Clone)]
pub struct ExternalMidiMonitorForm {
    monitor: MidiExternalMonitor,
    ports: Vec<String>,
}

impl ExternalMidiMonitorForm {
    pub(super) fn new(session: &Session) -> Self {
        Self { monitor: midi_external_monitor(session), ports: soundcraft_playback::beat_clock::destinations() }
    }

    pub(super) fn form(&mut self, app: &SoundApp, ui: &mut Ui, enter: bool) -> (bool, Option<(String, Value)>) {
        ui.checkbox(&mut self.monitor.enabled, text("Enable External MIDI Monitor"));
        let port = text("MIDI Output Port");
        ui.label(port);
        ui.horizontal(|ui| {
            crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.monitor.destination).desired_width(230.0)), port);
            let label = text("Available MIDI Outputs");
            ComboBox::from_id_salt("external_monitor_output")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for name in &self.ports {
                        ui.selectable_value(&mut self.monitor.destination, name.clone(), name);
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), label));
        });
        ui.horizontal(|ui| {
            let label = ui.label(text("MIDI Output Channel"));
            ui.add(DragValue::new(&mut self.monitor.channel).range(1..=16)).labelled_by(label.id);
        });
        if let Some(error) = app.player.as_ref().and_then(|player| player.external_midi_monitor_error()) {
            ui.label(crate::localized_format!("Could not open MIDI output: {}", error));
        }
        let mut result = (true, None);
        ui.horizontal(|ui| {
            let valid = self.monitor.valid();
            if ui.add_enabled(valid, egui::Button::new(text("Apply"))).clicked() || (enter && valid) {
                result = (false, Some(("setup.midi_external_monitor".into(), json!({"monitor": self.monitor}))));
            }
            if ui.button(text("Cancel")).clicked() {
                result = (false, None);
            }
        });
        result
    }
}
