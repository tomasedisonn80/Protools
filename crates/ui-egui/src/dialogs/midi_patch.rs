use crate::SoundApp;
use crate::localization::text;
use egui::{ComboBox, Ui};
use serde_json::{Value, json};
use soundcraft_engine::cmd::{MidiPatchSelection, midi_patch_definitions, midi_patch_selection};
use soundcraft_model::{Session, TrackId};

#[derive(Debug, Clone)]
pub struct MidiPatchPicker {
    track: TrackId,
    draft: Option<MidiPatchSelection>,
}

impl MidiPatchPicker {
    pub(super) fn new(session: &Session, track: TrackId) -> Self {
        Self { track, draft: midi_patch_selection(session, track) }
    }

    pub(super) fn form(&mut self, app: &SoundApp, ui: &mut Ui, enter: bool) -> (bool, Option<(String, Value)>) {
        let session = app.engine.session();
        if let Some(track) = session.track(self.track) {
            ui.label(&track.name);
        }
        let definitions = midi_patch_definitions(session);
        let mut draft = self.draft.clone();
        if let Some(definition) = definitions.first() {
            let mut selection = draft.take().unwrap_or_else(|| MidiPatchSelection { definition: definition.id.clone(), bank: [0, 0], program: 0 });
            let device = ComboBox::from_label(text("MIDI Device Definition"));
            let model = |id: &str| definitions.iter().find(|definition| definition.id == id).unwrap_or(definition);
            let label = |id: &str| {
                let device = model(id);
                format!("{} {}", device.manufacturer, device.model)
            };
            device.selected_text(label(&selection.definition)).show_ui(ui, |ui| {
                for definition in &definitions {
                    ui.selectable_value(&mut selection.definition, definition.id.clone(), label(&definition.id));
                }
            });
            let definition = model(&selection.definition);
            selection.definition.clone_from(&definition.id);
            if choose_patch(ui, &definition.banks, &mut selection.bank, &mut selection.program) {
                draft = Some(selection);
            }
        } else {
            ui.label(text("Import a MIDI device definition from Setup to choose named patches."));
        }
        self.draft = draft;
        let mut result = (true, None);
        ui.horizontal(|ui| {
            if ui.add_enabled(self.draft.is_some(), egui::Button::new(text("Apply"))).clicked() || (enter && self.draft.is_some()) {
                result = (false, Some(("track.midi_patch_names".into(), json!({"track": self.track, "patch": self.draft}))));
            }
            if ui.add_enabled(midi_patch_selection(session, self.track).is_some(), egui::Button::new(text("Clear"))).clicked() {
                result = (false, Some(("track.midi_patch_names".into(), json!({"track": self.track, "patch": null}))));
            }
            if ui.button(text("Cancel")).clicked() {
                result = (false, None);
            }
        });
        result
    }
}

fn choose_patch(ui: &mut Ui, banks: &[soundcraft_engine::cmd::MidiNamedBank], address: &mut [u8; 2], program: &mut u8) -> bool {
    let Some(first) = banks.first() else { return false };
    let bank = |address| banks.iter().find(|bank| bank.address == address).unwrap_or(first);
    *address = bank(*address).address;
    ComboBox::from_label(text("MIDI Bank")).selected_text(&bank(*address).name).show_ui(ui, |ui| {
        for bank in banks {
            ui.selectable_value(address, bank.address, &bank.name);
        }
    });
    let patches = &bank(*address).patches;
    let Some(first) = patches.first() else { return false };
    let patch = |program| patches.iter().find(|patch| patch.program == program).unwrap_or(first);
    *program = patch(*program).program;
    ComboBox::from_label(text("MIDI Program")).selected_text(&patch(*program).name).show_ui(ui, |ui| {
        for patch in patches {
            ui.selectable_value(program, patch.program, &patch.name);
        }
    });
    true
}
