use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_engine::deck::{DeckStatus, SUPPORTED};
use std::time::Duration;

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    if !SUPPORTED {
        ui.label(text("Serial deck control is unavailable on this platform"));
        return;
    }
    let id = ui.make_persistent_id("deck_serial_device");
    let mut device = ui.data(|data| data.get_temp::<String>(id)).unwrap_or_default();
    let pending = matches!(app.engine.deck_status(), DeckStatus::Pending { .. });
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Deck serial device"));
        ui.add_enabled(!pending, egui::TextEdit::singleline(&mut device).desired_width(175.0)).labelled_by(label.id);
        if ui.add_enabled(!pending && !device.trim().is_empty(), egui::Button::new(text("Cue deck to insertion"))).clicked() {
            let _ = app.run("transport.deck_locate", json!({"device":device.trim()}));
        }
    });
    ui.data_mut(|data| data.insert_temp(id, device));
    let status = match app.engine.deck_status() {
        DeckStatus::Idle => return,
        DeckStatus::Pending { requested } => {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
            crate::localized_format!("Waiting for deck cue to {requested}", requested = requested)
        }
        DeckStatus::Cued { requested, position, .. } => {
            crate::localized_format!("Deck acknowledged {requested} · position {position}", requested = requested, position = position)
        }
        DeckStatus::Failed { reason, .. } => text(reason.label()).into(),
    };
    let response = ui.label(&status);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
}
