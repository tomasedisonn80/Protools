use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_dsp::PluginInfo;
use soundcraft_engine::cmd::object_transfer_parameter;
use soundcraft_model::{TrackId, TrackKind};

#[derive(Clone, Default)]
struct Mapping {
    parameters: [Option<&'static str>; 3],
    reversed: [bool; 3],
}

pub(super) fn menu(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, slot: usize, plugin: &PluginInfo) {
    if !app.engine.session().track(track).is_some_and(|track| track.kind.is_audio_path() && track.kind != TrackKind::Master) {
        return;
    }
    let available = plugin.params.iter().filter(|param| object_transfer_parameter(param));
    if available.clone().count() < 3 {
        return;
    }
    let state = ui.scope_id().with((track, slot, plugin.id, "object automation mapping"));
    ui.menu_button(text("Copy Object Position Automation"), |ui| {
        let mut mapping = ui.data(|data| data.get_temp::<Mapping>(state)).unwrap_or_default();
        for (index, axis) in ["Left–Right", "Front–Back", "Height"].into_iter().enumerate() {
            ui.horizontal(|ui| {
                let label = ui.label(text(axis));
                let selected = &mut mapping.parameters[index];
                let name = selected.and_then(|id| plugin.param(id)).map_or(text("Select Parameter"), |param| param.name);
                egui::ComboBox::from_id_salt((state, index))
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for param in available.clone() {
                            ui.selectable_value(selected, Some(param.id), param.name);
                        }
                    })
                    .response
                    .labelled_by(label.id);
                ui.checkbox(&mut mapping.reversed[index], text("Reverse"));
            });
        }
        ui.label(text("Copying replaces the destination curves."));
        let [x, y, z] = mapping.parameters;
        let valid = x.is_some() && y.is_some() && z.is_some() && x != y && x != z && y != z;
        ui.horizontal(|ui| {
            for (direction, label) in [("to_track", "Copy to Track"), ("to_plugin", "Copy to Plug-in")] {
                if ui.add_enabled(valid, egui::Button::new(text(label))).clicked()
                    && app
                        .run(
                            "automation.transfer_object_pan",
                            json!({"track": track.0, "slot": slot, "direction": direction,
                        "parameters": mapping.parameters, "reverse_axes": mapping.reversed}),
                        )
                        .is_ok()
                {
                    ui.close();
                }
            }
        });
        ui.data_mut(|data| data.insert_temp(state, mapping));
    });
}
