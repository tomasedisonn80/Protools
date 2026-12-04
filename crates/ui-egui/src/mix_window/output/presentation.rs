use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_model::{
    TrackId,
    object_presentation::{ObjectPresentation, SpeakerZone},
};

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    let settings = ObjectPresentation::read(&app.engine.session().edit, track);
    let mut zone = settings.zone;
    egui::ComboBox::from_label(text("Speaker Zone")).selected_text(text(zone.label())).show_ui(ui, |ui| {
        for choice in SpeakerZone::ALL {
            ui.selectable_value(&mut zone, choice, text(choice.label()));
        }
    });
    if zone != settings.zone {
        let _ = app.run("mix.object_presentation", json!({"track":track,"zone":zone.id()}));
    }
    let mut extent = settings.extent * 100.0;
    let response = ui.add(egui::Slider::new(&mut extent, 0.0..=100.0).text(text("Object Extent")).suffix(" %").fixed_decimals(0));
    if response.changed() {
        let _ =
            app.engine.execute_merged("mix.object_presentation", &json!({"track":track,"extent":extent / 100.0}), &format!("object_extent:{track}"));
    }
    if response.drag_stopped() || response.lost_focus() {
        app.engine.end_merge();
    }
}
