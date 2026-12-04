use crate::{SoundApp, localization::text};
use egui::Ui;
use serde_json::json;
use soundcraft_model::{
    TrackId,
    surround_path::{Mode, SurroundPath},
};

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui, track: TrackId) {
    let mut path = SurroundPath::read(&app.engine.session().edit, track);
    let mut mode = path.mode;
    egui::ComboBox::from_label(text("Surround Path")).selected_text(text(mode.label())).show_ui(ui, |ui| {
        for choice in Mode::ALL {
            ui.selectable_value(&mut mode, choice, text(choice.label()));
        }
    });
    if mode != path.mode {
        let _ = app.run("mix.surround_path", json!({"track":track,"mode":mode.id()}));
    }
    if mode == Mode::Free {
        return;
    }
    for (key, label, value) in [("front", "Front Endpoint", &mut path.front), ("rear", "Rear Endpoint", &mut path.rear)] {
        let response = ui.add(egui::Slider::new(value, -1.0..=1.0).text(text(label)).fixed_decimals(2));
        if response.changed() {
            let _ = app.engine.execute_merged("mix.surround_path", &json!({"track":track,(key):value}), &format!("surround-path:{track}:{key}"));
        }
        if response.drag_stopped() || response.lost_focus() {
            app.engine.end_merge();
        }
    }
}
