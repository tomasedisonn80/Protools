use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_model::{Track, surround_height::HeightMode};

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: &Track) {
    let current = HeightMode::read(&app.engine.session().edit, track.id);
    let mut mode = current;
    egui::ComboBox::from_label(text("Height Mode")).selected_text(text(mode.label())).show_ui(ui, |ui| {
        for choice in HeightMode::ALL {
            ui.selectable_value(&mut mode, choice, text(choice.label()));
        }
    });
    if mode != current {
        let _ = app.run("mix.surround_pan", json!({"track":track.id,"height_mode":mode.id()}));
    }
    if current != HeightMode::Manual {
        let percent = (current.elevation(track.mixer.surround.unwrap_or_default()) * 100.0).round() as i32;
        ui.label(crate::localized_format!("Automatic Height {percent}%", percent = percent));
        if ui.button(text("Commit Height Automation")).clicked() {
            let _ = app.run("mix.commit_surround_height", json!({"track":track.id}));
        }
    }
}
