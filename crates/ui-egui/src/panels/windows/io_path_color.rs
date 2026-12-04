use crate::{SoundApp, localization::text};
use egui::{Color32, Ui};
use serde_json::json;
use soundcraft_model::route_color::Path;

const COLORS: [(&str, [u8; 3]); 8] = [
    ("Red", [225, 89, 98]),
    ("Orange", [226, 141, 73]),
    ("Yellow", [218, 196, 86]),
    ("Green", [105, 182, 108]),
    ("Teal", [61, 187, 171]),
    ("Blue", [97, 149, 234]),
    ("Purple", [172, 134, 229]),
    ("Pink", [225, 129, 183]),
];

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui, path: Path<'_>, name: &str, action: &str) {
    let session = app.engine.session();
    let current = path.color(&session.edit);
    let shown = path.effective(session);
    let mut picked = None;
    let label = crate::localized_format!("Path Color for {name}", name = name);
    let popup = ui.menu_button(label, |ui| {
        for (label, color) in COLORS {
            let [r, g, b] = color;
            let choice = egui::RichText::new(text(label)).color(Color32::from_rgb(r, g, b));
            if ui.selectable_label(current == Some(color), choice).clicked() {
                picked = Some(Some(color));
                ui.close();
            }
        }
        if ui.button(text("Clear Path Color")).clicked() {
            picked = Some(None);
            ui.close();
        }
    });
    if let Some([r, g, b]) = shown {
        let rect = popup.response.rect;
        let swatch = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 2.0), egui::vec2(2.0, (rect.height() - 4.0).max(1.0)));
        ui.painter().rect_filled(swatch, 1.0, Color32::from_rgb(r, g, b));
        if current.is_none() {
            let _ = popup.response.on_hover_text(text("Inherited Path Color"));
        }
    }
    if let Some(color) = picked {
        let _ = app.run("setup.io", json!({"action":action,"name":name,"color":color}));
    }
}
