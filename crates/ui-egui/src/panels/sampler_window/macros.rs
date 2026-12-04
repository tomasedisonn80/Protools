use crate::{SoundApp, localization::text};
use egui::{Role, Ui, WidgetInfo};
use serde_json::json;
use soundcraft_dsp::ParamInfo;
use soundcraft_engine::cmd::sampler_macro::{mapping, position, targets};
use soundcraft_model::{Insert, TrackId};

const COMMAND: &str = "mix.sampler_macro";

pub(super) fn draw(app: &mut SoundApp, ui: &mut Ui, track: TrackId, insert: &Insert) {
    egui::CollapsingHeader::new(text("Sampler Macro")).show(ui, |ui| {
        let mut percent = position(insert);
        ui.horizontal(|ui| {
            let label = ui.label(text("Macro Position (%)"));
            if ui.add(egui::DragValue::new(&mut percent).range(0.0..=100.0)).labelled_by(label.id).changed() {
                let _ = app.run(COMMAND, json!({"track":track,"action":"position","percent":percent}));
            }
            ui.menu_button(text("Add Macro Destination"), |ui| {
                for parameter in targets().iter().filter(|parameter| mapping(insert, parameter).is_none()) {
                    if ui.button(text(parameter.name)).clicked() {
                        let current = parameter.clamp(insert.params.get(parameter.id).copied().unwrap_or(parameter.default));
                        let _ = app.run(COMMAND, json!({"track":track,"action":"bind","param":parameter.id,"start":current,"end":parameter.max}));
                        ui.close();
                    }
                }
            });
        });
        for parameter in targets() {
            if let Some((start, end)) = mapping(insert, parameter) {
                ui.push_id(parameter.id, |ui| draw_destination(app, ui, track, parameter, start, end));
            }
        }
    });
}

fn draw_destination(app: &mut SoundApp, ui: &mut Ui, track: TrackId, parameter: &ParamInfo, mut start: f32, mut end: f32) {
    ui.horizontal_wrapped(|ui| {
        let name = text(parameter.name);
        ui.label(name);
        let start_label = ui.label(text("At 0%"));
        start_label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("At 0% for {name}", name = name)));
        let start_changed = ui.add(egui::DragValue::new(&mut start).range(parameter.min..=parameter.max)).labelled_by(start_label.id).changed();
        let end_label = ui.label(text("At 100%"));
        end_label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("At 100% for {name}", name = name)));
        let end_changed = ui.add(egui::DragValue::new(&mut end).range(parameter.min..=parameter.max)).labelled_by(end_label.id).changed();
        if start_changed || end_changed {
            let _ = app.run(COMMAND, json!({"track":track,"action":"bind","param":parameter.id,"start":start,"end":end}));
        }
        let remove = ui.button(text("Remove"));
        remove.widget_info(|| WidgetInfo::labeled(Role::Button, true, crate::localized_format!("Remove {name} from Macro", name = name)));
        if remove.clicked() {
            let _ = app.run(COMMAND, json!({"track":track,"action":"remove","param":parameter.id}));
        }
    });
}
