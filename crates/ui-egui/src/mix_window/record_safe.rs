use super::{SoundApp, Tokens, TrackId, json, pos2, vec2};

pub(crate) fn menu(app: &mut SoundApp, ui: &egui::Ui, track: TrackId, response: &egui::Response) {
    let mut safe = soundcraft_engine::record_safe(&app.engine.session().edit, track);
    if safe {
        let center = pos2(response.rect.right() - 6.0, response.rect.top() + 6.0);
        let rect = egui::Rect::from_center_size(center, vec2(9.0, 9.0));
        crate::icons::draw(ui.painter(), rect, "lock", Tokens::current().text);
    }
    response.context_menu(|ui| {
        if ui.checkbox(&mut safe, crate::localization::text("Record Safe")).changed() {
            let _ = app.run("mix.record_safe", json!({"track": track, "value": safe}));
            ui.close();
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};

    #[test]
    fn record_safe_protects_direct_and_group_arming_while_the_other_track_records_pcm() {
        let mut s = Session::default();
        let bus = s.add_bus("Recording feed", ChannelFormat::Stereo);
        let feed = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Generated feed"));
        let protected = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Protected"));
        let other = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Companion"));
        s.track_mut(feed).unwrap().mixer.output = Route::Bus(bus);
        for id in [protected, other] {
            s.track_mut(id).unwrap().mixer.input = Route::Bus(bus);
        }
        let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.375; 12_000], vec![-0.125; 12_000]] };
        let source = soundcraft_engine::io::add_source(&mut s, "Original capture fixture", audio, None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Capture audio", source, 0, 0, 12_000);
        soundcraft_engine::edit::place_clip(&mut s, feed, clip);
        let engine = soundcraft_engine::Engine::new(s);
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.run("track.group", json!({"tracks": [protected, other], "mix_controls": ["record"]})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            move |ui, app: &mut SoundApp| {
                let armed = app.engine.session().track(protected).unwrap().mixer.record_arm;
                let response = crate::widgets::rec_toggle(ui, egui::vec2(38.0, 18.0), armed, "Protected record enable");
                menu(app, ui, protected, &response);
                if response.clicked() {
                    app.run("mix.record_arm", json!({"track": protected})).unwrap();
                }
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Protected record enable").click_secondary();
        h.run_steps(2);
        h.get_by_label("Record Safe").click();
        h.run_steps(2);
        h.get_by_label("Protected record enable").click();
        h.run_steps(2);
        let app = h.state_mut();
        assert!(soundcraft_engine::record_safe(&app.engine.session().edit, protected));
        assert!(!app.engine.session().track(protected).unwrap().mixer.record_arm);
        app.run("mix.record_arm", json!({"track": other, "value": true})).unwrap();
        assert!(!app.engine.session().track(protected).unwrap().mixer.record_arm);
        assert!(app.engine.session().track(other).unwrap().mixer.record_arm);

        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        if app.engine.transport.record_ready {
            app.run("transport.play", json!({})).unwrap();
            app.handle_transport(0.0);
        }
        assert!(app.engine.transport.recording, "{}", app.ui.status);
        for _ in 0..12 {
            callback(&mut [0.0; 512]);
            app.handle_transport(0.0);
        }
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        let s = app.engine.session();
        assert!(s.track(protected).unwrap().clips().is_empty());
        let clips = s.track(other).unwrap().clips();
        assert_eq!(clips.len(), 1);
        let take = s.pool.get(clips[0].source().unwrap()).unwrap();
        for (channel, amplitude) in take.buffer.channels.iter().zip([0.375, -0.125]) {
            assert!(channel.iter().filter(|sample| (**sample - amplitude).abs() < 1e-6).count() >= 1_000);
        }
        if let Some(dir) = &app.fallback_take_dir {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
