use crate::{SoundApp, localization::text};
use egui::{ComboBox, DragValue, Grid, RichText, Ui};
use serde_json::json;
use soundcraft_model::renderer_monitor::{self, Downmix, Profile};

mod presets;

fn mode_label(mode: Downmix) -> &'static str {
    text(match mode {
        Downmix::Itu => "ITU Stereo",
        Downmix::Binaural => "Binaural Headphones",
        Downmix::FrontPair => "Front Left and Right",
    })
}

pub(super) fn source_controls(app: &mut SoundApp, ui: &mut Ui) {
    let session = app.engine.session();
    let current = renderer_monitor::bus(session);
    let current_id = current.map(|bus| bus.id);
    let mut chosen = current_id;
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_label(text("Renderer Monitor Source"))
            .selected_text(current.map_or_else(|| text("Main Mix"), |bus| bus.name.as_str()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, text("Main Mix"));
                for bus in session.busses.iter().filter(|bus| renderer_monitor::available(session, bus.id)) {
                    ui.selectable_value(&mut chosen, Some(bus.id), &bus.name);
                }
            });
    });
    if chosen != current_id && app.run("setup.renderer_monitor_bus", json!({"bus":chosen})).is_ok() {
        app.refresh_playback_monitor();
    }
    if let Some(bus) = renderer_monitor::bus(app.engine.session()).map(|bus| bus.id)
        && ui.button(text("Bounce Monitor Feed…")).clicked()
    {
        app.dialogs.open_bounce(&app.engine, Some(bus));
    }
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
                    for mode in [Downmix::Itu, Downmix::FrontPair, Downmix::Binaural] {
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
        headphone_controls(app, ui);
    });
}

pub(super) fn program_downmix_controls(app: &mut SoundApp, ui: &mut Ui) {
    let loaded = app.run("file.program_downmix_info", json!({})).is_ok_and(|result| !result["profile"].is_null());
    ui.horizontal_wrapped(|ui| {
        let status = text(if loaded { "Program downmix configured" } else { "Standard stereo delivery downmix" });
        ui.label(status).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        if ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(text("Import Program Downmix…"))).clicked()
            && let Some(path) = app.services.pick_open.as_ref().and_then(|pick| pick("file.program_downmix", &["json"]))
        {
            match crate::dialogs::unicode(&path)
                .map_err(|error| error.to_string())
                .and_then(|path| app.run("file.program_downmix", json!({"path":path})))
            {
                Ok(_) => {}
                Err(error) => app.ui.status = crate::localization::error_text(&error),
            }
        }
        if ui.add_enabled(loaded, egui::Button::new(text("Clear Program Downmix"))).clicked() {
            let _ = app.run("file.program_downmix", json!({"clear":true}));
        }
    });
}

fn headphone_controls(app: &mut SoundApp, ui: &mut Ui) {
    let loaded = app.ui.headphone_profile.is_some_and(|profile| profile.is_valid());
    ui.horizontal_wrapped(|ui| {
        let status = text(if loaded { "Personal headphone calibration loaded" } else { "Standard headphone calibration" });
        ui.label(status).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        if ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(text("Load Headphone Calibration…"))).clicked()
            && let Some(path) = app.services.pick_open.as_ref().and_then(|pick| pick("ui.headphone_profile", &["json"]))
        {
            let result = crate::dialogs::unicode(&path)
                .map_err(|error| error.to_string())
                .and_then(|path| app.run("ui.headphone_profile", json!({"path":path})));
            if let Err(error) = result {
                app.ui.status = crate::localization::error_text(&error);
            }
        }
        if ui.add_enabled(loaded, egui::Button::new(text("Clear Headphone Calibration"))).clicked() {
            let _ = app.run("ui.headphone_profile", json!({"clear":true}));
        }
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
    fn imported_program_downmix_routes_and_trims_each_delivery_speaker_without_altering_the_master() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, Speaker, TrackKind};
        let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-downmix-ui").unwrap();
        let matrix = folder.join("delivery.json");
        let route = |trim_db, left, right| json!({"trim_db":trim_db,"left":left,"right":right});
        let profile = json!({"version":1,"channels":{
            "L":route(-6.0,0.0,1.0), "R":route(0.0,1.0,0.0), "C":route(-12.0,0.5,0.25),
            "LFE":route(0.0,0.0,0.0), "Ls":route(0.0,-0.5,0.0), "Rs":route(0.0,0.0,0.5)
        }});
        std::fs::write(&matrix, serde_json::to_vec(&profile).unwrap()).unwrap();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(matrix.clone()))), ..Default::default() };
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        let format = ChannelFormat::Surround51;
        let track = s.add_track(TrackKind::Audio, format, Some("Generated surround bed"));
        let mut pcm = vec![vec![0.0; 1024]; format.channels()];
        for (speaker, range) in [
            (Speaker::L, 32..160),
            (Speaker::R, 224..352),
            (Speaker::C, 416..544),
            (Speaker::Lfe, 608..736),
            (Speaker::Ls, 768..864),
            (Speaker::Rs, 896..992),
        ] {
            let i = format.speakers().iter().position(|candidate| *candidate == speaker).unwrap();
            pcm[i][range].fill(0.25);
        }
        let source = soundcraft_engine::io::add_source(
            s,
            "Generated channels",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: pcm },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Calibration bed", source, 0, 0, 1024);
        soundcraft_engine::edit::place_clip(s, track, clip);

        let export = |engine: &mut soundcraft_engine::Engine, name: &str| {
            let path = folder.join(format!("{name}.wav"));
            let report = engine
                .execute("file.export_adm_bundle", &json!({"path":path,"tracks":[track.0],"start":0,"end":1024,"renders":["stereo","5.1"]}))
                .unwrap();
            let read = |index: usize| std::fs::read(report["renders"][index]["path"].as_str().unwrap()).unwrap();
            (std::fs::read(path).unwrap(), read(0), read(1))
        };
        let before = export(&mut engine, "Before");
        let app = SoundApp::new(engine, None, services);
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .build_ui_state(|ui, app| program_downmix_controls(app, ui), app);
        h.run_steps(2);
        h.get_by_label("Import Program Downmix…").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Status, "Program downmix configured");
        assert_eq!(h.state_mut().run("file.program_downmix_info", json!({})).unwrap()["profile"], profile);

        let (bundle, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session_bytes(&mut reopened, "Delivery session", &bundle).unwrap();
        let after = export(&mut reopened, "After");
        assert_eq!(after.0, before.0, "master audio and authored metadata do not change");
        assert_eq!(after.2, before.2, "the discrete speaker re-render does not change");
        let (_, decoded) = craft_audio::decode(&after.1, Some("wav")).unwrap();
        let sample = |frame| [decoded.channels[0][frame], decoded.channels[1][frame]];
        let close = |actual: [f32; 2], expected: [f32; 2]| {
            assert!(actual.iter().zip(expected).all(|(a, b)| (a - b).abs() < 2e-6), "{actual:?} != {expected:?}")
        };
        close(sample(90), [0.0, 0.25 * 10.0_f32.powf(-6.0 / 20.0)]);
        close(sample(280), [0.25, 0.0]);
        close(sample(470), [0.125, 0.0625].map(|value| value * 10.0_f32.powf(-12.0 / 20.0)));
        close(sample(680), [0.0, 0.0]);
        close(sample(810), [-0.125, 0.0]);
        close(sample(950), [0.0, 0.125]);

        h.get_by_label("Clear Program Downmix").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Status, "Standard stereo delivery downmix");
        assert!(h.state_mut().run("file.program_downmix_info", json!({})).unwrap()["profile"].is_null());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn headphone_calibration_button_loads_and_clears_a_local_profile_without_an_edit() {
        let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-headphone-ui").unwrap();
        let path = folder.join("personal.json");
        std::fs::write(&path, r#"{"version":1,"interaural_delay_us":500,"ear_trim_db":[-6.0,3.0]}"#).unwrap();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(path.clone()))), ..Default::default() };
        let app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        let before = app.engine.session().to_json().unwrap();
        let mut h =
            Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(|ui, app| headphone_controls(app, ui), app);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Load Headphone Calibration…").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Status, "Personal headphone calibration loaded");
        let profile = h.state().ui.headphone_profile.unwrap();
        let serialized = serde_json::to_string(&h.state().ui).unwrap();
        let restored: crate::UiState = serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored.headphone_profile, Some(profile));
        assert_eq!(h.state().engine.session().to_json().unwrap(), before);
        h.get_by_role_and_label(egui::Role::Button, "Clear Headphone Calibration").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Status, "Standard headphone calibration");
        assert!(h.state().ui.headphone_profile.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn renderer_monitor_source_opens_bounce_for_its_own_mastered_feed() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("setup.create_renderer_inputs", json!({})).unwrap();
        let feed = app.engine.session_mut().add_bus("Renderer Return Mix", soundcraft_model::ChannelFormat::Stereo);
        let master =
            app.engine.session_mut().add_track(soundcraft_model::TrackKind::Master, soundcraft_model::ChannelFormat::Stereo, Some("Monitor Master"));
        app.run("track.output", json!({"track":master,"output":"Renderer Return Mix"})).unwrap();
        app.run("mix.insert", json!({"track":master,"slot":0,"plugin":"eq_7band","params":{"lpf_on":1.0,"lpf_freq":1500.0}})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_100.0, 750.0))
            .build_ui_state(|ui, app| source_controls(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Renderer Monitor Source").click();
        h.run_steps(3);
        assert!(h.query_by_label("Renderer Bed").is_none());
        h.get_by_label("Renderer Return Mix").click_accesskit();
        h.run_steps(3);
        assert_eq!(renderer_monitor::bus(h.state().engine.session()).map(|bus| bus.id), Some(feed));
        h.get_by_role_and_label(egui::Role::Button, "Bounce Monitor Feed…").click_accesskit();
        h.run_steps(3);
        assert!(matches!(h.state().dialogs.open, Some(crate::dialogs::Dialog::Bounce { source: Some(bus), .. }) if bus == feed));
    }

    #[test]
    fn renderer_headphone_downmix_is_available_in_the_monitor_and_persists_on_reopen() {
        let app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_000.0, 750.0))
            .build_ui_state(|ui, app| controls(app, ui), app);
        h.run_steps(2);
        h.get_by_label("Monitor Trim and Downmix").click();
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Stereo Downmix").click();
        h.run_steps(4);
        h.get_by_label("Binaural Headphones").click_accesskit();
        h.run_steps(4);
        assert_eq!(Profile::read(&h.state().engine.session().edit).downmix, Downmix::Binaural);
        let location = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Binaural-Monitor").unwrap();
        let path = location.join("Headphones.scraft");
        let app = h.state_mut();
        app.run("session.save", json!({"path":path})).unwrap();
        app.run("session.new", json!({"name":"Another project"})).unwrap();
        assert_eq!(Profile::read(&app.engine.session().edit).downmix, Downmix::Itu);
        app.run("session.open", json!({"path":path})).unwrap();
        assert_eq!(Profile::read(&app.engine.session().edit).downmix, Downmix::Binaural);
        std::fs::remove_dir_all(location).unwrap();
    }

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
