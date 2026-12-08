use crate::SoundApp;
use crate::localization::text;
use egui::{ComboBox, DragValue, TextEdit, Ui};
use serde_json::{Value, json};
use soundcraft_model::{MidiProgramOutput, Session, TrackId, midi_program_output};

#[derive(Debug, Clone)]
pub struct MidiProgramForm {
    track: TrackId,
    setting: MidiProgramOutput,
    ports: Vec<String>,
}

impl MidiProgramForm {
    pub(super) fn new(session: &Session, track: TrackId) -> Self {
        let named = soundcraft_engine::cmd::midi_patch_selection(session, track);
        let setting = midi_program_output(session, track).unwrap_or_else(|| MidiProgramOutput {
            destination: String::new(),
            channel: 1,
            bank: named.as_ref().map_or([0, 0], |entry| entry.bank),
            program: named.map_or(0, |entry| entry.program),
        });
        let ports = soundcraft_playback::beat_clock::destinations();
        Self { track, setting, ports }
    }

    pub(super) fn form(&mut self, app: &SoundApp, ui: &mut Ui, enter: bool) -> (bool, Option<(String, Value)>) {
        if let Some(track) = app.engine.session().track(self.track) {
            ui.label(&track.name);
        }
        let port = text("MIDI Output Port");
        ui.label(port);
        ui.horizontal(|ui| {
            crate::widgets::named_text_field(ui.add(TextEdit::singleline(&mut self.setting.destination).desired_width(230.0)), port);
            let label = text("Available MIDI Outputs");
            ComboBox::from_id_salt("program_output_port")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for name in &self.ports {
                        ui.selectable_value(&mut self.setting.destination, name.clone(), name);
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), label));
        });
        ui.label(text("For a local virtual MIDI receiver, enter loop-midi:PORT."));
        let [msb, lsb] = &mut self.setting.bank;
        number(ui, "MIDI Output Channel", &mut self.setting.channel, 1..=16);
        number(ui, "Bank Select MSB", msb, 0..=127);
        number(ui, "Bank Select LSB", lsb, 0..=127);
        number(ui, "Default MIDI Program", &mut self.setting.program, 0..=127);
        if let Some(error) = app.player.as_ref().and_then(|player| player.midi_program_output_error(&self.setting.destination)) {
            ui.label(crate::localized_format!("Could not open MIDI output: {}", error));
        }
        let mut result = (true, None);
        ui.horizontal(|ui| {
            let valid = self.setting.valid();
            if ui.add_enabled(valid, egui::Button::new(text("Apply"))).clicked() || (enter && valid) {
                result = (false, Some(("track.midi_program_output".into(), json!({"track":self.track, "output":self.setting}))));
            }
            if ui.button(text("Disable Program Output")).clicked() {
                result = (false, Some(("track.midi_program_output".into(), json!({"track":self.track, "output":null}))));
            }
            if ui.button(text("Cancel")).clicked() {
                result = (false, None);
            }
        });
        result
    }
}

fn number(ui: &mut Ui, source: &str, value: &mut u8, range: std::ops::RangeInclusive<u8>) {
    ui.horizontal(|ui| {
        let label = ui.label(text(source));
        ui.add(DragValue::new(value).range(range)).labelled_by(label.id);
    });
}
