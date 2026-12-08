use crate::{
    SoundApp,
    localization::{error_text, text},
};
use egui::{ComboBox, DragValue, TextEdit, Ui};
use serde_json::json;
use soundcraft_model::{ChannelFormat, TrackKind, renderer_returns as returns};

#[derive(Clone)]
struct Draft {
    id: Option<u16>,
    name: String,
    format: ChannelFormat,
    first: u16,
    error: Option<String>,
}

impl Default for Draft {
    fn default() -> Self {
        Self { id: None, name: String::new(), format: ChannelFormat::Stereo, first: 1, error: None }
    }
}

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui) {
    ui.collapsing(text("Renderer Return Feeds"), |ui| {
        let key = ui.scope_id().with(("renderer-return-draft", app.doc_epoch));
        let mut draft = ui.data(|data| data.get_temp::<Draft>(key)).unwrap_or_default();
        let session = app.engine.session_arc();
        let current = draft.id.and_then(|id| returns::feeds(&session.edit).find(|feed| feed.id == id));
        let mut chosen = current.map(|feed| feed.id);
        ComboBox::from_label(text("Return Feed")).selected_text(current.map_or_else(|| text("New Return Feed"), |feed| feed.name)).show_ui(
            ui,
            |ui| {
                ui.selectable_value(&mut chosen, None, text("New Return Feed"));
                for feed in returns::feeds(&session.edit) {
                    ui.selectable_value(&mut chosen, Some(feed.id), feed.name);
                }
            },
        );
        if chosen != draft.id {
            draft = chosen.and_then(|id| returns::feeds(&session.edit).find(|feed| feed.id == id)).map_or_else(Draft::default, |feed| Draft {
                id: Some(feed.id),
                name: feed.name.to_owned(),
                format: feed.format,
                first: feed.first + 1,
                error: None,
            });
        }
        ui.horizontal_wrapped(|ui| {
            let name = ui.label(text("Return Name"));
            ui.add(TextEdit::singleline(&mut draft.name).char_limit(128)).labelled_by(name.id);
            ComboBox::from_label(text("Return Channel Format")).selected_text(draft.format.label()).show_ui(ui, |ui| {
                for format in ChannelFormat::ALL.into_iter().filter(|format| (2..=16).contains(&format.channels())) {
                    ui.selectable_value(&mut draft.format, format, format.label());
                }
            });
            let start = ui.label(text("First Device Input"));
            let last = returns::MAX_CAPTURE_CHANNELS.saturating_sub(draft.format.channels()) as u16 + 1;
            ui.add(DragValue::new(&mut draft.first).range(1..=last)).labelled_by(start.id);
            if ui.add_enabled(!draft.name.trim().is_empty(), egui::Button::new(text("Save Return Feed"))).clicked() {
                let mut arguments = json!({"name":draft.name,"first_channel":draft.first,"format":draft.format.label()});
                if let Some(id) = draft.id {
                    arguments["id"] = json!(id);
                }
                match app.run("setup.renderer_return", arguments) {
                    Ok(report) => {
                        draft.id = report.get("id").and_then(serde_json::Value::as_u64).and_then(|value| u16::try_from(value).ok());
                        draft.error = None;
                    }
                    Err(error) => draft.error = Some(error_text(&error)),
                }
            }
        });
        if chosen == draft.id
            && let Some(feed) = current.filter(|feed| Some(feed.id) == draft.id)
        {
            let mut enabled = feed.online;
            if ui.checkbox(&mut enabled, text("Return Feed Online")).changed() {
                draft.error = app.run("setup.renderer_return_online", json!({"id":feed.id,"online":enabled})).err().map(|error| error_text(&error));
            }
            let span = feed.span();
            let status = crate::localized_format!(
                "{name} · Device inputs {first}–{last} · {state}",
                name = feed.name,
                first = span.start + 1,
                last = span.end,
                state = text(if enabled { "Enabled" } else { "Offline" })
            );
            announce(ui, &status);
            if enabled && app.recorder.as_ref().is_some_and(|device| device.channels < span.end) {
                announce(ui, text("The active input device does not expose all channels for this return."));
            }
        }
        if let Some(error) = &draft.error {
            announce(ui, error);
        }
        ui.data_mut(|data| data.insert_temp(key, draft));
        assign(app, ui);
    });
}

fn assign(app: &mut SoundApp, ui: &mut Ui) {
    let session = app.engine.session_arc();
    let tracks = app.engine.header_tracks();
    let [id] = tracks.as_slice() else { return };
    let Some(track) = session.track(*id).filter(|track| track.kind == TrackKind::Audio) else { return };
    let current = returns::id(&track.mixer.input);
    let mut chosen = current;
    let label = crate::localized_format!("Renderer Return Input for {track}", track = &track.name);
    let feeds: Vec<_> = returns::feeds(&session.edit).filter(|feed| feed.format == track.format).collect();
    ComboBox::from_label(label)
        .selected_text(returns::selected(&session, &track.mixer.input).map_or_else(|| text("No Renderer Return").to_owned(), label_for))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut chosen, None, text("No Renderer Return"));
            for feed in feeds {
                ui.selectable_value(&mut chosen, Some(feed.id), label_for(feed));
            }
        });
    if chosen != current
        && let Err(error) = app.run("mix.renderer_return_input", json!({"track":id,"id":chosen}))
    {
        app.ui.status = error_text(&error);
    }
}

pub(crate) fn label_for(feed: returns::Feed<'_>) -> String {
    if feed.online { feed.name.to_string() } else { crate::localized_format!("{name} (offline)", name = feed.name) }
}

fn announce(ui: &mut Ui, message: &str) {
    let response = ui.label(message);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, message));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;

    #[test]
    fn renderer_return_panel_assigns_matching_tracks_and_keeps_an_offline_subscription() {
        let mut engine = Engine::default();
        let stereo = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo Print"));
        let wide = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Surround51, Some("Wide Print"));
        soundcraft_model::header_selection::set(&mut engine.session_mut().edit, &[stereo]);
        for (name, format, first) in [("Stereo Render", "stereo", 2), ("Wide Render", "5.1", 5)] {
            engine.execute("setup.renderer_return", &json!({"name":name,"format":format,"first_channel":first})).unwrap();
        }
        let app = SoundApp::new(engine, None, Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(980.0, 740.0))
            .build_ui_state(|ui, app: &mut SoundApp| show(app, ui), app);
        h.run_steps(3);
        h.get_by_label("Renderer Return Feeds").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Renderer Return Input for Stereo Print").click();
        h.run_steps(3);
        assert!(h.query_by_label("Wide Render").is_none(), "a stereo track cannot select the 5.1 return");
        h.get_by_label("Stereo Render").click_accesskit();
        h.run_steps(3);
        let track = h.state().engine.session().track(stereo).unwrap();
        assert_eq!(returns::id(&track.mixer.input), Some(1));
        assert!(track.mixer.input_monitor);
        soundcraft_model::header_selection::set(&mut h.state_mut().engine.session_mut().edit, &[wide]);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Renderer Return Input for Wide Print").click();
        h.run_steps(3);
        assert!(h.query_by_label("Stereo Render").is_none(), "a 5.1 track cannot select the stereo return");
        h.get_by_label("Wide Render").click_accesskit();
        h.run_steps(3);
        assert_eq!(returns::id(&h.state().engine.session().track(wide).unwrap().mixer.input), Some(2));

        h.get_by_role_and_label(egui::Role::ComboBox, "Return Feed").click();
        h.run_steps(3);
        h.get_by_label("Stereo Render").click_accesskit();
        h.run_steps(3);
        h.get_by_label("Return Feed Online").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Status, "Stereo Render · Device inputs 2–3 · Offline");
        let session = h.state().engine.session();
        assert_eq!(returns::id(&session.track(stereo).unwrap().mixer.input), Some(1));
        assert!(returns::live(session, session.track(stereo).unwrap()).is_none());
        assert!(returns::live(session, session.track(wide).unwrap()).is_some());
    }
}
