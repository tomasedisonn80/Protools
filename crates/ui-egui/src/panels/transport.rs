use super::{Align2, Rect, Sense, SoundApp, Tokens, json, mono, pos2, vec2};
use soundcraft_model::SessionPosition;

pub(super) fn transport_window(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_transport;
    if !open {
        return;
    }
    let t = Tokens::current();
    egui::Window::new(crate::localization::text("Transport"))
        .id(egui::Id::unique("Transport"))
        .open(&mut open)
        .resizable(false)
        .default_pos(pos2(400.0, 500.0))
        .show(ctx, |ui| {
            let flags = app.engine.session().edit.flags.clone();
            let expanded = flags.contains("view.transport.expanded");
            ui.horizontal(|ui| {
                for (icon, cmd) in [
                    ("rtz", "transport.rtz"),
                    ("rewind", "transport.rewind"),
                    ("stop", "transport.stop"),
                    ("play", "transport.play"),
                    ("ffwd", "transport.fast_forward"),
                    ("end", "transport.go_to_end"),
                    ("record", "transport.record"),
                ] {
                    let resp = crate::widgets::icon_button(
                        ui,
                        vec2(34.0, 26.0),
                        icon,
                        (cmd == "transport.play" && app.is_playing()) || (cmd == "transport.record" && app.engine.transport.recording),
                        cmd,
                    );
                    if cmd == "transport.record"
                        && let Some(why) = app.record_hint()
                    {
                        egui::Tooltip::for_widget(&resp).show(|ui| ui.label(why));
                    }
                    if resp.clicked() {
                        let _ = app.run(cmd, json!({}));
                    }
                }
                if flags.contains("view.transport.output_meters") {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 26.0), Sense::hover());
                    let m = app.main_meter;
                    let profile = soundcraft_model::metering::MeterConfig::from_edit(&app.engine.session().edit).profile(true);
                    crate::widgets::meter_with(ui, Rect::from_min_size(r.min, vec2(10.0, 26.0)), m.level[0], m.hold[0], m.clip, &profile);
                    crate::widgets::meter_with(
                        ui,
                        Rect::from_min_size(pos2(r.min.x + 12.0, r.min.y), vec2(10.0, 26.0)),
                        m.level[1],
                        m.hold[1],
                        m.clip,
                        &profile,
                    );
                }
            });
            #[cfg(not(target_arch = "wasm32"))]
            crate::transport_link::controls(app, ui);
            crate::toolbar::midi_activity(app, ui);
            if flags.contains("options.dynamic_transport") {
                dynamic_playback_start(app, ui);
            }
            if app.engine.transport.recording {
                if ui.button(crate::localization::text("Cancel Take")).clicked() {
                    let _ = app.run("transport.cancel_record", json!({}));
                }
            } else if flags.contains("transport.prepared") {
                if ui.button(crate::localization::text("Cancel Preparation")).clicked() {
                    let _ = app.run("transport.stop", json!({}));
                }
            } else if ui.button(crate::localization::text("Prepare Record")).clicked() {
                let _ = app.run("transport.prepare_record", json!({}));
            }
            if flags.contains("transport.prepared") {
                let prepared = crate::localization::text("Recording Prepared");
                let status = ui.label(prepared);
                status.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, prepared));
                ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            if !app.engine.transport.recording && !app.is_playing() {
                if flags.contains("transport.play_prepared") {
                    let prepared = crate::localization::text("Playback Prepared");
                    let status = ui.label(prepared);
                    status.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, prepared));
                    ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
                } else if ui.button(crate::localization::text("Prime Playback")).clicked() {
                    let _ = app.run("transport.prime_playback", json!({}));
                }
            }
            let mut quick_punch = flags.contains("options.quick_punch");
            if ui
                .add_enabled(!app.engine.transport.recording, egui::Checkbox::new(&mut quick_punch, crate::localization::text("QuickPunch")))
                .changed()
            {
                let _ = app.run("options.quick_punch", json!({"value": quick_punch}));
            }
            let mut audio_navigation = flags.contains("options.audio_during_fast_forward");
            if ui
                .add_enabled(
                    !app.engine.transport.recording,
                    egui::Checkbox::new(&mut audio_navigation, crate::localization::text("Audio During Fast Forward and Rewind")),
                )
                .changed()
            {
                let _ = app.run("options.audio_during_fast_forward", json!({"value": audio_navigation}));
            }
            let mut wait_for_note = flags.contains("options.midi_wait_for_note");
            if ui
                .add_enabled(
                    !app.engine.transport.recording,
                    egui::Checkbox::new(&mut wait_for_note, crate::localization::text("Record on First MIDI Note")),
                )
                .changed()
            {
                let _ = app.run("options.midi_wait_for_note", json!({"value": wait_for_note}));
            }
            let current_voice_limit = app.engine.session().edit.values.get(soundcraft_mix::VOICE_LIMIT).copied().unwrap_or(0.0) as u32;
            let mut voice_limit = current_voice_limit;
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Playback Voice Limit"));
                let response = ui.add(egui::DragValue::new(&mut voice_limit).range(0..=256)).labelled_by(label.id);
                if response.changed() {
                    let _ = app.run("mix.voice_limit", json!({"limit": voice_limit}));
                }
            });
            if app.engine.transport.record_ready {
                let text = crate::localization::text("Transport Ready to Record");
                let status = ui.label(text);
                status.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, text));
                ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            let s = app.engine.session();
            let fmt = |x: i64| s.format_timeline_position(x, s.edit.main_counter);
            if flags.contains("view.transport.counters") || expanded || flags.is_empty() {
                ui.label(egui::RichText::new(fmt(app.position())).font(mono(20.0)).color(t.counter_text));
            }
            if expanded {
                let e = s.edit.clone();
                let mut lengths = [None; 2];
                egui::Grid::new("tx_exp").num_columns(4).show(ui, |ui| {
                    ui.label(crate::localization::text("Start"));
                    ui.label(egui::RichText::new(fmt(e.selection.start)).font(mono(11.0)));
                    lengths[0] = roll_length_editor(ui, crate::localization::text("Pre-roll"), s.sample_rate.seconds(e.pre_roll));
                    ui.end_row();
                    ui.label(crate::localization::text("End"));
                    ui.label(egui::RichText::new(fmt(e.selection.end)).font(mono(11.0)));
                    lengths[1] = roll_length_editor(ui, crate::localization::text("Post-roll"), s.sample_rate.seconds(e.post_roll));
                    ui.end_row();
                });
                for (command, seconds) in ["options.pre_roll", "options.post_roll"].into_iter().zip(lengths) {
                    if let Some(seconds) = seconds {
                        let _ = app.run(command, json!({"length": {"seconds": seconds}}));
                    }
                }
            }
            if expanded {
                let mut fade = soundcraft_engine::cmd::monitor_start_fade_ms(app.engine.session());
                let changed = ui
                    .horizontal(|ui| {
                        let label = ui.label(crate::localization::text("Transport Start Fade"));
                        ui.add(egui::DragValue::new(&mut fade).range(0..=soundcraft_engine::cmd::MAX_MONITOR_START_FADE_MS).suffix(" ms"))
                            .labelled_by(label.id)
                            .changed()
                    })
                    .inner;
                if changed {
                    let _ = app.run("transport.monitor_start_fade", json!({"milliseconds": fade}));
                }
            }
            if flags.contains("view.transport.midi_controls") || expanded {
                let (click, countoff, merge, loop_rec, prepost, pre_on, post_on) = {
                    let e = &app.engine.session().edit;
                    (
                        e.click,
                        e.countoff,
                        e.midi_merge,
                        e.loop_record,
                        e.pre_post_roll,
                        !e.flag("options.pre_roll_disabled"),
                        !e.flag("options.post_roll_disabled"),
                    )
                };
                ui.horizontal(|ui| {
                    for (label, on, cmd) in [
                        ("Click", click, "options.click"),
                        ("Count Off", countoff, "options.countoff"),
                        ("MIDI Merge", merge, "options.midi_merge"),
                        ("Loop Rec", loop_rec, "options.loop_record"),
                        ("Pre/Post", prepost, "options.pre_post_roll"),
                        ("Pre", pre_on, "options.pre_roll_enabled"),
                        ("Post", post_on, "options.post_roll_enabled"),
                    ] {
                        if ui.selectable_label(on, crate::localization::text(label)).clicked() {
                            let _ = app.run(cmd, json!({}));
                        }
                    }
                });
                let tick = app.engine.session().tempo.samples_to_ticks(app.position(), app.engine.session().sample_rate);
                let bpm = app.engine.session().tempo.tempo_at_tick(tick);
                let m = app.engine.session().tempo.meter_at_tick(tick);
                ui.label(
                    egui::RichText::new(crate::localized_format!("♩ = {bpm:.2}   {n}/{d}", bpm = bpm, n = m.numerator, d = m.denominator))
                        .font(mono(12.0))
                        .color(t.counter_text),
                );
            }
        });
    app.ui.show_transport = open;
}

fn roll_length_editor(ui: &mut egui::Ui, label: &str, mut seconds: f64) -> Option<f64> {
    let label = ui.label(label);
    ui.add(egui::DragValue::new(&mut seconds).range(0.0..=f64::MAX).speed(0.01).max_decimals(6).suffix(" s"))
        .labelled_by(label.id)
        .changed()
        .then_some(seconds)
}

pub(super) fn big_counter(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_big_counter;
    if !open {
        return;
    }
    egui::Window::new(crate::localization::text("Big Counter"))
        .id(egui::Id::unique("Big Counter"))
        .open(&mut open)
        .default_size(vec2(520.0, 110.0))
        .show(ctx, |ui| {
            let s = app.engine.session_arc();
            let at = app.position();
            let secondary = soundcraft_engine::cmd::secondary_timecode_rate(&s);
            let text = crate::localization::text;
            egui::ComboBox::from_label(text("Secondary timecode rate"))
                .selected_text(secondary.map_or_else(|| text("Off"), soundcraft_time::FrameRate::label))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(secondary.is_none(), text("Off")).clicked() {
                        let _ = app.run("view.secondary_timecode", json!({"rate":null}));
                    }
                    for rate in soundcraft_time::FrameRate::ALL {
                        if ui.selectable_label(secondary == Some(rate), rate.label()).clicked() {
                            let _ = app.run("view.secondary_timecode", json!({"rate":rate.label()}));
                        }
                    }
                });
            let t = Tokens::current();
            let r = ui.available_rect_before_wrap();
            ui.painter().rect_filled(r, 4.0, t.big_counter_bg);
            if let Some(secondary) = secondary {
                let size = (r.height() * 0.33).clamp(18.0, 48.0);
                ui.vertical_centered(|ui| {
                    for rate in [s.frame_rate, secondary] {
                        let count = soundcraft_engine::cmd::timecode_at_rate(&s, at, rate);
                        let readout = crate::localized_format!("{count} · {rate} fps", count = count, rate = rate.label());
                        ui.label(egui::RichText::new(readout).font(mono(size)).color(t.counter_text));
                    }
                });
            } else {
                let txt = s.format_timeline_position(at, s.edit.main_counter);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, txt, mono((r.height() * 0.6).clamp(20.0, 120.0)), t.counter_text);
            }
        });
    app.ui.show_big_counter = open;
}

fn dynamic_playback_start(app: &mut SoundApp, ui: &mut egui::Ui) {
    let mut at = soundcraft_engine::cmd::dynamic_playback_start(app.engine.session());
    ui.horizontal(|ui| {
        let title = ui.label(crate::localization::text("Playback Start (Samples)"));
        let input = egui::DragValue::new(&mut at).range(0..=soundcraft_time::MAX_POSITION);
        if ui.add(input).labelled_by(title.id).changed() {
            let _ = app.run("transport.dynamic_start", json!({"at": at}));
        }
        if ui.button(crate::localization::text("Use Timeline Start")).clicked() {
            let _ = app.run("transport.dynamic_start", json!({"at": null}));
        }
    });
}

#[cfg(test)]
mod counter_tests {
    #[test]
    fn big_counter_shows_aligned_24_and_drop_frame_timecodes_together() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_time::FrameRate;

        let mut engine = soundcraft_engine::Engine::default();
        engine.session_mut().frame_rate = FrameRate::Fps24;
        let cue = engine.session().sample_rate.samples(61.5);
        engine.execute("edit.select", &json!({"start":cue})).unwrap();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_big_counter = true;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(1120.0, 700.0))
            .build_ui_state(|ui, app| super::big_counter(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Secondary timecode rate").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("29.97 Drop").click();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Label, "00:01:01:12 · 24 fps");
        h.get_by_role_and_label(egui::Role::Label, "00:01:01;15 · 29.97 Drop fps");
        assert_eq!(h.state().position(), cue);
        assert_eq!(h.state().engine.session().frame_rate, FrameRate::Fps24);
    }
}

#[cfg(test)]
mod transport_control_tests {
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_time::Range;

    #[test]
    fn priming_prepares_playback_without_rolling_and_play_reuses_the_snapshot() {
        let engine = soundcraft_engine::Engine::default();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        let (player, _) = crate::Player::callback_fixture(app.engine.session_arc());
        app.player = Some(player);
        app.ui.show_transport = true;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(640.0, 480.0))
            .build_ui_state(|ui, app| super::transport_window(app, ui.ctx()), app);
        h.run_steps(4);
        h.get_by_label("Prime Playback").click();
        h.run_steps(2);
        h.state_mut().handle_transport(0.0);
        h.run_steps(2);
        assert!(!h.state().is_playing(), "priming leaves the playhead stopped");
        assert!(h.state().engine.session().edit.flag("transport.play_prepared"));
        assert!(
            h.state().primed_playback.as_ref().is_some_and(|prepared| std::sync::Arc::ptr_eq(prepared, &h.state().engine.session_arc())),
            "priming keeps the exact session snapshot handed to the player"
        );
        h.get_by_role_and_label(egui::Role::Button, "transport.play").click();
        h.run_steps(2);
        h.state_mut().handle_transport(0.0);
        h.run_steps(2);
        assert!(h.state().is_playing(), "Play starts from the primed snapshot");
        assert!(h.state().primed_playback.is_none(), "Play consumes the primed snapshot instead of preparing it again");
        assert!(!h.state().engine.session().edit.flag("transport.play_prepared"));
    }

    #[test]
    fn prepare_and_roll_toggles_are_available_on_the_transport_panel() {
        let mut engine = soundcraft_engine::Engine::default();
        engine.session_mut().edit.selection = Range::point(96_000);
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        let track = app.run("track.new", json!({"name": "Take", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap();
        app.run("track.input", json!({"track": track, "input": "In 1"})).unwrap();
        app.run("mix.record_arm", json!({"track": track, "value": true})).unwrap();
        let (player, _) = crate::Player::callback_fixture(app.engine.session_arc());
        let (recorder, _) = soundcraft_playback::record::Recorder::callback_fixture(48_000, 1);
        app.player = Some(player);
        app.recorder = Some(recorder);
        app.ui.show_transport = true;
        app.engine.session_mut().edit.set_flag("view.transport.expanded", true);
        app.engine.session_mut().edit.set_flag("view.transport.midi_controls", true);
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(640.0, 640.0))
            .build_ui_state(|ui, app| super::transport_window(app, ui.ctx()), app);
        h.run_steps(4);
        h.get_by_label("Prepare Record").click();
        h.run_steps(2);
        h.state_mut().handle_transport(0.0);
        h.run_steps(2);
        assert!(h.state().engine.session().edit.flag("transport.prepared"), "status: {}", h.state().ui.status);
        assert!(!h.state().engine.transport.recording);
        h.get_by_label("Cancel Preparation").click();
        h.run_steps(2);
        h.state_mut().handle_transport(0.0);
        h.run_steps(2);
        assert!(!h.state().engine.session().edit.flag("transport.prepared"));
        h.get_by_role_and_label(egui::Role::Button, "Post").click();
        h.run_steps(3);
        assert!(
            h.state().engine.session().edit.flag("options.post_roll_disabled"),
            "status: {} pre: {} post: {}",
            h.state().ui.status,
            h.state().engine.session().edit.flag("options.pre_roll_disabled"),
            h.state().engine.session().edit.flag("options.post_roll_disabled")
        );
    }

    #[test]
    fn the_transport_panel_sets_and_clears_the_playback_voice_limit() {
        let engine = soundcraft_engine::Engine::default();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_transport = true;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(640.0, 640.0))
            .build_ui_state(|ui, app: &mut crate::SoundApp| super::transport_window(app, ui.ctx()), app);
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::SpinButton, "Playback Voice Limit").set_value_accesskit(2.0);
        h.run_steps(2);
        assert_eq!(h.state().engine.session().edit.values.get(soundcraft_mix::VOICE_LIMIT), Some(&2.0));
        h.get_by_role_and_label(egui::Role::SpinButton, "Playback Voice Limit").set_value_accesskit(0.0);
        h.run_steps(2);
        assert!(!h.state().engine.session().edit.values.contains_key(soundcraft_mix::VOICE_LIMIT));
    }
}
