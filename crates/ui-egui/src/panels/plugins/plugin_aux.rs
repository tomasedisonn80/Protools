use crate::SoundApp;
use serde_json::json;
use soundcraft_model::{TrackId, plugin_aux};

pub(crate) fn menu(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, slot: Option<usize>, plugin: &str) {
    if app.engine.session().track(track).is_none_or(|track| track.kind == soundcraft_model::TrackKind::Master) {
        return;
    }
    let ports = soundcraft_clap_host::auxiliary_outputs(plugin);
    if ports.is_empty() {
        return;
    }
    ui.menu_button(crate::localization::text("Plugin Auxiliary Outputs"), |ui| {
        for port in ports {
            let s = app.engine.session();
            let current = plugin_aux::routes(&s.edit)
                .find(|route| route.track == track && route.slot == slot && route.port == port.id && route.plugin == plugin)
                .map(|route| route.bus);
            let mut selected = current;
            let buses: Vec<_> = s.busses.iter().filter(|bus| bus.format.channels() == port.channels as usize).collect();
            let detached = crate::localization::text("No Output");
            let caption = if port.name.is_empty() { crate::localized_format!("Auxiliary Output {}", port.id) } else { port.name };
            ui.menu_button(&caption, |ui| {
                ui.selectable_value(&mut selected, None, detached);
                for bus in buses {
                    ui.selectable_value(&mut selected, Some(bus.id), &bus.name);
                }
            });
            if selected != current {
                let slot = slot.map_or_else(|| json!("instrument"), |slot| json!(slot));
                if let Err(error) = app.run("mix.plugin_aux_output", json!({"track": track, "slot": slot, "port": port.id, "bus": selected})) {
                    app.ui.status = crate::localization::error_text(&error.to_string());
                }
            }
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Route, Session, TrackKind};
    use soundcraft_playback::record::{RoutedInput, TakeFiles};
    use soundcraft_time::Range;

    #[test]
    fn native_clap_aux_output_menu_monitors_and_records_only_the_chosen_port() {
        let _palette = crate::theme::lock_test_palette();
        crate::clap_test_fixture::fixture_dir();
        let plugin = "clap:org.soundcraft.test.aux-output";
        let mut session = Session::default();
        let producer = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Host track"));
        let receiver = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Recorder track"));
        let bus = session.add_bus("Dedicated CLAP Return", ChannelFormat::Stereo);
        let mixer = &mut session.track_mut(receiver).unwrap().mixer;
        mixer.input = Route::Bus(bus);
        mixer.input_monitor = true;
        mixer.record_arm = true;
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.run("mix.insert", json!({"track": producer, "slot": 0, "plugin": plugin})).unwrap();
        let render = |s: &Session| soundcraft_mix::render_range(s, Range::new(0, 4096), 128);
        let main = render(app.engine.session());
        assert!((main[0][3000] - 0.125).abs() < 1e-5 && (main[1][3000] - 0.25).abs() < 1e-5);
        assert!(plugin_aux::routes(&app.engine.session().edit).next().is_none());

        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(800.0, 500.0))
            .build_ui_state(move |ui, app| menu(app, ui, producer, Some(0), plugin), app);
        h.run_steps(3);
        h.get_by_label("Plugin Auxiliary Outputs").click();
        h.run_steps(2);
        h.get_by_label("Isolated Return").click();
        h.run_steps(2);
        h.get_by_label("Dedicated CLAP Return").click();
        h.run_steps(2);
        let assigned = h.state().engine.session().edit.clone();
        let route = plugin_aux::routes(&assigned).next().unwrap();
        assert_eq!((route.port, route.bus), (37, bus));

        let mut s = h.state().engine.session().clone();
        s.track_mut(producer).unwrap().mixer.output = Route::None;
        let stereo = soundcraft_mix::render_bus(&s, bus, Range::new(0, 4096), 128);
        assert!((stereo[0][3000] + 0.375).abs() < 1e-5 && (stereo[1][3000] + 0.625).abs() < 1e-5);
        let rate = s.sample_rate.hz();
        let session = std::sync::Arc::new(s);
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(session.clone());
        player.update_session(session);
        let mut take = player.routed_recorder(rate, vec![RoutedInput::Bus(bus, 0), RoutedInput::Bus(bus, 1)]);
        let root = std::env::temp_dir().join(format!("soundcraft-clap-aux-capture-{}", std::process::id()));
        let path = root.join("Auxiliary.wav");
        std::fs::create_dir_all(&root).unwrap();
        let files = TakeFiles { samples: soundcraft_engine::io::take_file_samples(rate, rate), part: soundcraft_engine::io::take_part };
        take.arm(vec![(receiver, vec![0, 1], path.clone())], files).unwrap();
        player.set_recording(true);
        player.play(0, Some(4096), None);
        let mut monitor = vec![0.0f32; 512];
        for _ in 0..12 {
            callback(&mut monitor);
        }
        assert!(monitor.chunks_exact(2).any(|pair| (pair[0] + 0.375).abs() < 1e-5 && (pair[1] + 0.625).abs() < 1e-5));
        player.stop();
        callback(&mut monitor);
        let (takes, error) = take.finish();
        assert_eq!(error, None);
        assert_eq!(takes, vec![(receiver, path.clone())]);
        let audio = craft_audio::decode(&std::fs::read(&path).unwrap(), None).unwrap().1;
        assert_eq!(audio.channels.len(), 2);
        for (channel, signal) in audio.channels.iter().zip([-0.375f32, -0.625]) {
            assert!(channel.len() >= 1024);
            assert!(channel.iter().filter(|sample| (**sample - signal).abs() < 1e-5).count() > 1000);
            assert!(channel.iter().all(|sample| sample.abs() < 1e-5 || (*sample - signal).abs() < 1e-5));
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
