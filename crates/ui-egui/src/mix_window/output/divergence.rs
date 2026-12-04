use crate::{SoundApp, localization::text};
use soundcraft_model::{TrackId, surround_divergence::SurroundDivergence};

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    let mut values = SurroundDivergence::read(&app.engine.session().edit, track);
    for (key, label, value) in [
        ("front", "Front Divergence", &mut values.front),
        ("rear", "Rear Divergence", &mut values.rear),
        ("depth", "Front-to-Back Divergence", &mut values.depth),
    ] {
        let response = ui.add(egui::Slider::new(value, 0.0..=1.0).text(text(label)).fixed_decimals(2));
        if response.changed() {
            let params = serde_json::json!({"track": track, (key): value});
            let _ = app.engine.execute_merged("mix.surround_divergence", &params, &format!("surround-divergence:{track}:{key}"));
        }
        if response.drag_stopped() || response.lost_focus() {
            app.engine.end_merge();
        }
    }
}
