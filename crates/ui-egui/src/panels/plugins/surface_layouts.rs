use super::{SoundApp, Ui, json};
use soundcraft_model::TrackId;
use std::path::Path;

pub(super) fn menu(app: &mut SoundApp, ui: &mut Ui, track: TrackId, slot: usize) {
    let mut controls = soundcraft_engine::cmd::MIDI_SURFACE_PARAMETER_CC;
    let assigned = controls.any(|cc| {
        soundcraft_engine::cmd::midi_surface_parameter(app.engine.session(), cc).is_some_and(|binding| binding.track == track && binding.slot == slot)
    });
    ui.menu_button(crate::localization::text("Surface Layout"), |ui| {
        let export = "setup.midi_surface_layout_export";
        let import = "setup.midi_surface_layout_import";
        if ui
            .add_enabled(assigned && app.services.pick_save.is_some(), egui::Button::new(crate::localization::text("Export Surface Layout")))
            .clicked()
            && let Some(path) = app.services.pick_save.as_ref().and_then(|pick| pick(export, Path::new("Surface Layout.json")))
        {
            file_command(app, export, track, slot, &path);
            ui.close();
        }
        if ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(crate::localization::text("Import Surface Layout"))).clicked()
            && let Some(path) = app.services.pick_open.as_ref().and_then(|pick| pick(import, &["json"]))
        {
            file_command(app, import, track, slot, &path);
            ui.close();
        }
    });
}

fn file_command(app: &mut SoundApp, command: &str, track: TrackId, slot: usize, path: &Path) {
    match crate::dialogs::unicode(path) {
        Ok(path) => {
            let _ = app.run(command, json!({"track": track, "slot": slot, "path": path}));
        }
        Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};
    use soundcraft_playback::midi::MidiInputs;

    #[test]
    fn exported_plugin_layout_rebinds_two_controls_in_another_surface_profile() {
        let _palette = crate::theme::lock_test_palette();
        let path = std::env::temp_dir().join(format!("soundcraft-controller-layout-{}.json", std::process::id()));
        let chosen = path.clone();
        let mut first = SoundApp::new(
            soundcraft_engine::Engine::default(),
            None,
            crate::Services { pick_save: Some(Box::new(move |_, _| Some(chosen.clone()))), ..crate::Services::default() },
        );
        let src = first.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Layout source"));
        first.run("mix.insert", json!({"track": src, "plugin": "eq_1band", "slot": 0})).unwrap();
        first.run("setup.midi_surface", json!({"source": "Original console", "channel": 8})).unwrap();
        for (cc, parameter) in [(27, "output_gain"), (24, "gain")] {
            first.run("setup.midi_surface_parameter", json!({"cc": cc, "binding": {"track": src, "slot": 0, "param": parameter}})).unwrap();
        }
        let mut original = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .build_ui_state(move |ui, app: &mut SoundApp| menu(app, ui, src, 0), first);
        original.run_steps(2);
        original.get_by_label("Surface Layout").click();
        original.run_steps(2);
        original.get_by_label("Export Surface Layout").click();
        original.run_steps(2);
        let json_text = soundcraft_engine::io::read_text(&path).unwrap();
        let serialized: serde_json::Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(serialized["bindings"], json!([{"cc": 24, "parameter": "gain"}, {"cc": 27, "parameter": "output_gain"}]));
        assert!(!json_text.contains("Original console"));
        assert!(!json_text.contains("Layout source"));

        let chosen = path.clone();
        let mut second = SoundApp::new(
            soundcraft_engine::Engine::default(),
            None,
            crate::Services { pick_open: Some(Box::new(move |_, _| Some(chosen.clone()))), ..crate::Services::default() },
        );
        second.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unrelated"));
        let dst = second.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Layout destination"));
        assert_ne!(src, dst);
        second.run("mix.insert", json!({"track": dst, "plugin": "eq_1band", "slot": 1})).unwrap();
        second.run("setup.midi_surface", json!({"source": "Replacement console", "channel": 3})).unwrap();
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Replacement console".into()]);
        let feed = inputs.feed().clone();
        let port = feed.ports().assign("Replacement console");
        second.midi_inputs = Some(inputs);
        let mut restored = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .build_ui_state(move |ui, app: &mut SoundApp| menu(app, ui, dst, 1), second);
        restored.run_steps(2);
        restored.get_by_label("Surface Layout").click();
        restored.run_steps(2);
        restored.get_by_label("Import Surface Layout").click();
        restored.run_steps(2);
        let current = restored.state().engine.session();
        assert_eq!(soundcraft_engine::cmd::midi_surface(current), (Some("Replacement console"), 3));
        for (cc, parameter) in [(24, "gain"), (27, "output_gain")] {
            let binding = soundcraft_engine::cmd::midi_surface_parameter(current, cc).unwrap();
            assert_eq!((binding.track, binding.slot, binding.parameter.id), (dst, 1, parameter));
        }
        let app = restored.state_mut();
        app.receive_midi_surface();
        feed.receive(port, &[0xB2, 24, 127]);
        feed.receive(port, &[0xB2, 27, 0]);
        app.receive_midi_surface();
        let params = &app.engine.session().track(dst).unwrap().mixer.inserts[1].as_ref().unwrap().params;
        assert_eq!((params["gain"], params["output_gain"]), (24.0, -24.0));
        let before = app.engine.session_arc();
        let malformed = path.with_file_name(format!("soundcraft-controller-layout-invalid-{}.json", std::process::id()));
        let mut bad_file = serialized;
        bad_file["bindings"][1]["cc"] = json!(24);
        std::fs::write(&malformed, serde_json::to_vec(&bad_file).unwrap()).unwrap();
        assert!(app.run("setup.midi_surface_layout_import", json!({"track": dst, "slot": 1, "path": malformed})).is_err());
        assert!(std::sync::Arc::ptr_eq(&before, &app.engine.session_arc()));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(malformed).unwrap();
    }
}
