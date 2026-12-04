use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_engine::deck::{DeckStatus, SUPPORTED};
use std::path::Path;
use std::time::Duration;

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    if !SUPPORTED {
        ui.label(text("Serial deck control is unavailable on this platform"));
        return;
    }
    let id = ui.make_persistent_id("deck_serial_device");
    let mut device = ui.data(|data| data.get_temp::<String>(id)).unwrap_or_default();
    let pending = app.engine.deck_transport_pending() || matches!(app.engine.deck_status(), DeckStatus::Pending { .. });
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Deck serial device"));
        ui.add_enabled(!pending, egui::TextEdit::singleline(&mut device).desired_width(175.0)).labelled_by(label.id);
        if ui.add_enabled(!pending && Path::new(device.trim()).is_absolute(), egui::Button::new(text("Cue deck to insertion"))).clicked() {
            let _ = app.run("transport.deck_locate", json!({"device":device.trim()}));
        }
    });
    preroll_controls(app, ui, device.trim(), pending);
    playback_controls(app, ui, device.trim(), pending);
    rehearsal_controls(app, ui, device.trim(), pending);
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
        DeckStatus::Synchronizing { .. } => text("Waiting for a deck position").into(),
        DeckStatus::Aligned { position } => crate::localized_format!("Deck and local transport aligning to {position}", position = position),
        DeckStatus::Playing { position } => crate::localized_format!("Deck acknowledged playback at {position}", position = position),
        DeckStatus::RehearsalAccepted { position, end, channels } => {
            let channels = channels.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
            crate::localized_format!(
                "Deck accepted rehearsal from {position} to {end} · channels {channels}",
                position = position,
                end = end,
                channels = channels
            )
        }
        DeckStatus::Failed { reason, .. } => text(reason.label()).into(),
    };
    let response = ui.label(&status);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

fn rehearsal_controls(app: &mut SoundApp, ui: &mut egui::Ui, device: &str, pending: bool) {
    let key = ui.make_persistent_id("deck_monitor_channels");
    let mut channel_entry = ui.data(|data| data.get_temp::<String>(key)).unwrap_or_default();
    let ready = !pending && Path::new(device).is_absolute();
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Deck monitor channels"));
        ui.add_enabled(ready, egui::TextEdit::singleline(&mut channel_entry).desired_width(90.0).hint_text("1, 3")).labelled_by(label.id);
        let channels = channel_entry.split(',').map(|part| part.trim().parse::<u8>()).collect::<Result<Vec<_>, _>>();
        let valid = channels.as_ref().is_ok_and(|channels| channels.iter().all(|n| (1..=64).contains(n)));
        if ui.add_enabled(ready && valid, egui::Button::new(text("Rehearse selected range"))).clicked()
            && let Ok(channels) = channels
        {
            let _ = app.run("transport.deck_rehearse", json!({"device":device,"channels":channels}));
        }
    });
    ui.data_mut(|data| data.insert_temp(key, channel_entry));
}

fn playback_controls(app: &mut SoundApp, ui: &mut egui::Ui, device: &str, pending: bool) {
    let key = ui.make_persistent_id("deck_leader");
    let mut deck_leads = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    let ready = !pending && Path::new(device).is_absolute();
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Playback starts from"));
        ui.add_enabled_ui(ready, |ui| {
            let selected = if deck_leads { text("Deck position") } else { text("DAW cursor") };
            let combo = egui::ComboBox::from_id_salt("deck_leader").selected_text(selected).show_ui(ui, |ui| {
                ui.selectable_value(&mut deck_leads, false, text("DAW cursor"));
                ui.selectable_value(&mut deck_leads, true, text("Deck position"));
            });
            combo.response.labelled_by(label.id);
        });
        if ui.add_enabled(ready, egui::Button::new(text("Synchronize deck playback"))).clicked() {
            let leader = if deck_leads { "deck" } else { "cursor" };
            let _ = app.run("transport.deck_play", json!({"device":device,"leader":leader}));
        }
    });
    ui.data_mut(|data| data.insert_temp(key, deck_leads));
}

fn preroll_controls(app: &mut SoundApp, ui: &mut egui::Ui, device: &str, pending: bool) {
    let path = Path::new(device);
    let ready = !pending && path.is_absolute();
    let mut frames = app.engine.deck_servo_preroll(path);
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Deck servo preroll (frames)"));
        if ui.add_enabled(ready, egui::DragValue::new(&mut frames)).labelled_by(label.id).changed() {
            let _ = app.run("setup.deck_servo_preroll", json!({"device":device,"frames":frames}));
        }
        if ui.add_enabled(ready, egui::Button::new(text("Cue deck before edit"))).clicked() {
            let _ = app.run("transport.deck_preroll", json!({"device":device}));
        }
    });
}
