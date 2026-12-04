use crate::{SoundApp, localization::text};
use egui::{ComboBox, DragValue, Grid, RichText, Ui};
use serde_json::json;
use soundcraft_model::renderer_monitor::{Downmix, Profile};

mod presets;

fn mode_label(mode: Downmix) -> &'static str {
    text(match mode {
        Downmix::Itu => "ITU Stereo",
        Downmix::FrontPair => "Front Left and Right",
    })
}

pub(super) fn controls(app: &mut SoundApp, ui: &mut Ui) {
    ui.collapsing(text("Monitor Trim and Downmix"), |ui| {
        let current = Profile::read(&app.engine.session().edit);
        let defaults = app.ui.renderer_monitor_default;
        let mut proposed = current;
        Grid::new("renderer monitor comparison").show(ui, |ui| {
            ui.label("");
            ui.strong(text("This Session"));
            ui.strong(text("New Sessions"));
            ui.end_row();
            let downmix = ui.label(text("Stereo Downmix"));
            ComboBox::from_id_salt("renderer downmix")
                .selected_text(mode_label(proposed.downmix))
                .show_ui(ui, |ui| {
                    for mode in [Downmix::Itu, Downmix::FrontPair] {
                        ui.selectable_value(&mut proposed.downmix, mode, mode_label(mode));
                    }
                })
                .response
                .labelled_by(downmix.id);
            comparison(ui, mode_label(defaults.downmix), proposed.downmix != defaults.downmix);
            ui.end_row();
            for (index, source) in ["Output Trim", "Center Trim", "Surround Trim", "Height Trim"].into_iter().enumerate() {
                let row = ui.label(text(source));
                ui.add(DragValue::new(&mut proposed.trim_db[index]).range(Profile::TRIM_RANGE).speed(0.1).suffix(" dB").update_while_editing(false))
                    .labelled_by(row.id);
                comparison(ui, format!("{:.1} dB", defaults.trim_db[index]), proposed.trim_db[index] != defaults.trim_db[index]);
                ui.end_row();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(current != defaults, egui::Button::new(text("Use New Session Defaults"))).clicked() {
                proposed = defaults;
            }
            if ui.add_enabled(proposed != defaults, egui::Button::new(text("Set as New Session Defaults"))).clicked() {
                let _ = app.run("ui.set", json!({"renderer_monitor_default":proposed}));
            }
        });
        if proposed != current {
            let _ = app.run("setup.renderer_monitor", json!({"profile":proposed}));
        }
        presets::controls(app, ui);
    });
}

fn comparison(ui: &mut Ui, label: impl Into<String>, differs: bool) {
    let label = RichText::new(label);
    ui.label(if differs { label.strong() } else { label });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn renderer_monitor_compares_session_and_new_defaults_before_copying_each_scope() {
        let session = Profile { downmix: Downmix::Itu, trim_db: [-3.0, -4.0, 0.0, 0.0] };
        let defaults = Profile { downmix: Downmix::FrontPair, trim_db: [1.0, 0.0, -2.0, 0.0] };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("setup.renderer_monitor", json!({"profile":session})).unwrap();
        app.run("ui.set", json!({"renderer_monitor_default":defaults})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_000.0, 750.0))
            .build_ui_state(|ui, app| controls(app, ui), app);
        h.run_steps(2);
        h.get_by_label("Monitor Trim and Downmix").click();
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Stereo Downmix");
        assert!(h.query_by_label("Front Left and Right").is_some());
        assert!(h.query_by_label("1.0 dB").is_some());
        assert_eq!(Profile::read(&h.state().engine.session().edit), session);
        assert_eq!(h.state().ui.renderer_monitor_default, defaults);
        h.get_by_label("Use New Session Defaults").click();
        h.run_steps(3);
        assert_eq!(Profile::read(&h.state().engine.session().edit), defaults);
        assert!(h.state_mut().engine.undo());
        assert_eq!(Profile::read(&h.state().engine.session().edit), session);
        assert_eq!(h.state().ui.renderer_monitor_default, defaults);
        h.run_steps(2);
        h.get_by_label("Set as New Session Defaults").click();
        h.run_steps(3);
        assert_eq!(h.state().ui.renderer_monitor_default, session);
        assert_eq!(Profile::read(&h.state().engine.session().edit), session);
        let app = h.state_mut();
        app.run("setup.renderer_monitor", json!({"profile":defaults})).unwrap();
        app.run("session.new", json!({"name":"New renderer reference"})).unwrap();
        assert_eq!(Profile::read(&app.engine.session().edit), session);
    }
}
