use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_model::{
    TrackId,
    surround_path::{Mode, SurroundPath},
};

#[derive(Clone, Copy)]
struct Destination {
    seconds: f32,
    x: f32,
    y: f32,
}

impl Default for Destination {
    fn default() -> Self {
        Self { seconds: 1.0, x: 0.0, y: 1.0 }
    }
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    if SurroundPath::read(&app.engine.session().edit, track).mode != Mode::Free {
        return;
    }
    egui::CollapsingHeader::new(text("Pan Glide")).id_salt(track).show(ui, |ui| {
        let id = ui.scope_id().with((app.doc_epoch, track));
        let mut values: Destination = ui.data(|data| data.get_temp(id)).unwrap_or_default();
        ui.add(egui::Slider::new(&mut values.seconds, 0.05..=30.0).text(text("Glide Duration")).suffix(" s").fixed_decimals(2));
        ui.add(egui::Slider::new(&mut values.x, -1.0..=1.0).text(text("Glide Left–Right")).fixed_decimals(2));
        ui.add(egui::Slider::new(&mut values.y, -1.0..=1.0).text(text("Glide Front–Back")).fixed_decimals(2));
        ui.data_mut(|data| data.insert_temp(id, values));
        if ui.add_enabled(app.engine.transport.playing, egui::Button::new(text("Write Glide"))).clicked() {
            let _ = app.run("mix.surround_glide", json!({"track":track,"seconds":values.seconds,"x":values.x,"y":values.y}));
        }
    });
}
