//! The Output window, as in Pro Tools: one track's volume fader and readout, pan, Solo and Mute,
//! floating over the Edit window. The fader button beside a track's Output selector opens it.

use super::routing::{destination_meter, output_name, paint_route_color, route_popup};
use super::sends::{Readout, editable_readout, parse_db, parse_pan};
use super::{
    SoundApp, Tokens, TrackId, TrackKind, db_text, json, output_format, pan_knob, pan_text, surround_pan_controls, surround_panned, text_toggle,
    track_fader, vec2,
};
use crate::widgets::{SelectorLabels, selector_box_named};

mod cluster;
mod divergence;
mod glide;
mod height;
mod presentation;
mod trajectory;

/// Open this track's Output controls, or close them when they are already open.
pub(crate) fn toggle_output_window(app: &mut SoundApp, track: TrackId) {
    let windows = &mut app.ui.output_windows;
    if let Some(index) = windows.iter().position(|&id| id == track) {
        windows.remove(index);
    } else {
        windows.push(track);
    }
}

pub(crate) fn output_window_id(document: u64, track: TrackId) -> egui::Id {
    egui::Id::unique(("output_window", document, track))
}

pub(super) fn output_windows(app: &mut SoundApp, ctx: &egui::Context) {
    for (index, track) in app.ui.output_windows.clone().into_iter().enumerate() {
        if !output_window_contents(app, ctx, track, index) {
            app.ui.output_windows.retain(|&id| id != track);
        }
    }
}

/// Returns false when this window closes or its track disappears.
fn output_window_contents(app: &mut SoundApp, ctx: &egui::Context, id: TrackId, index: usize) -> bool {
    let Some(track) = app.engine.session().track(id).cloned() else { return false };
    let t = Tokens::current();
    let name = track.name.clone();
    // The readouts' ids name the document too: a value typed for a track of the old session
    // never reaches a track of the new one with the same id.
    let doc = app.doc_epoch;
    let mut open = true;
    egui::Window::new(format!("{name} · Output"))
        .id(output_window_id(doc, id))
        .open(&mut open)
        .auto_sized()
        .collapsible(false)
        .default_pos(super::default_route_window_position(ctx, index))
        .show(ctx, |ui| {
            ui.set_width(150.0);
            ui.vertical_centered(|ui| {
                let route = output_name(app, &track);
                let label = crate::localized_format!("Output destination for {}", name);
                let destination = ui
                    .push_id(("output_destination", doc, id.0), |ui| {
                        let width = ui.available_width();
                        selector_box_named(ui, width, 18.0, &route, t.counter_text, SelectorLabels { name: &label, value: &route, tooltip: &label })
                    })
                    .inner;
                paint_route_color(app, ui, destination.rect, &track.mixer.output);
                route_popup(app, &destination, id, false);
                destination_meter(app, ui, &track.mixer.output, &crate::localized_format!("Output destination meter for {}", name));
                if track.kind != TrackKind::Master {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add_space(((ui.available_width() - 48.0) / 2.0).max(0.0));
                        if text_toggle(ui, vec2(22.0, 18.0), "S", track.mixer.solo, t.solo, &format!("{name} output solo")).clicked() {
                            let _ = app.run("mix.solo", json!({"track": id.0}));
                        }
                        let mute = text_toggle(ui, vec2(22.0, 18.0), "M", app.mute_button_value(&track), t.mute, &format!("{name} output mute"));
                        app.hold_mute_button(id, &mute);
                    });
                }
                if surround_panned(app, &track) {
                    let format = output_format(app, &track);
                    surround_pan_controls(app, ui, &track, format, 100.0, crate::localization::text("Output window"));
                    if soundcraft_model::surround_path::SurroundPath::supports(format) {
                        trajectory::show(app, ui, id);
                        divergence::show(app, ui, id);
                    }
                    glide::show(app, ui, id);
                    if format.has_height() {
                        height::show(app, ui, &track);
                    }
                    if soundcraft_model::side_contribution::supported(format) {
                        let mut percent = soundcraft_model::side_contribution::read(&app.engine.session().edit, track.id);
                        let control = egui::Slider::new(&mut percent, 0.0..=100.0).text(crate::localization::text("Side Contribution")).suffix(" %");
                        let response = ui.add(control);
                        if response.changed() {
                            let _ =
                                app.engine.execute_merged("mix.surround_pan", &json!({"track":id,"side":percent}), &format!("surround-side:{id}"));
                        }
                        if response.drag_stopped() || response.lost_focus() {
                            app.engine.end_merge();
                        }
                    }
                } else if !track.mixer.pan.is_empty() && track.kind != TrackKind::Vca {
                    ui.horizontal(|ui| {
                        let n = track.mixer.pan.len().min(2);
                        ui.add_space(((ui.available_width() - 36.0 * n as f32) / 2.0).max(0.0));
                        for i in 0..n {
                            ui.vertical(|ui| {
                                let mut v = track.mixer.pan.get(i).copied().unwrap_or(0.0);
                                let before = v;
                                pan_knob(ui, 32.0, &mut v, &format!("{name} output pan {} (drag; double-click centres)", i + 1));
                                if (v - before).abs() > f32::EPSILON {
                                    app.set_pan_merged(id, i, v, &format!("pan:{}:{i}", id.0));
                                }
                                let (pr, _) = ui.allocate_exact_size(vec2(32.0, 13.0), egui::Sense::hover());
                                ui.painter().rect_filled(pr, 1.0, t.counter_bg);
                                let (_, typed) = editable_readout(
                                    ui,
                                    pr,
                                    ui.scope_id().with(("output_pan_value", doc, id.0, i)),
                                    Readout {
                                        name: &format!("{name} output pan {} value", i + 1),
                                        display: &pan_text(v),
                                        edit_initial: &format!("{:.0}", v * 100.0),
                                        parse: parse_pan,
                                        reset: 0.0,
                                    },
                                );
                                // The strip's merge key, so a typed value joins a running automation pass.
                                if let Some(v) = typed {
                                    app.set_pan_merged(id, i, v, &format!("pan:{}:{i}", id.0));
                                }
                            });
                        }
                    });
                }
                let destination_format = output_format(app, &track);
                cluster::show(app, ui, &track, destination_format);
                if destination_format.channels() > 2
                    && !destination_format.is_ambisonic()
                    && soundcraft_model::object_presentation::is_object(&app.engine.session().edit, track.id)
                {
                    presentation::show(app, ui, track.id);
                }
                let (fr, _) = ui.allocate_exact_size(vec2(56.0, 220.0), egui::Sense::hover());
                // Distinct from the strip's "<track> level", so a label query while the Mix window
                // is open still picks one node.
                let volume = if soundcraft_model::volume_trim_fader(&track) || app.vca_ride_fader(&track) || app.volume_preview_controls().is_some() {
                    app.displayed_volume(&track)
                } else {
                    track.mixer.volume_db
                };
                if let Some((db, ignore_groups)) = track_fader(ui, fr, volume, ui.scope_id().with("output_fader"), &format!("{name} output level")) {
                    app.drag_track_fader(id, db, ignore_groups);
                }
                let (rr, _) = ui.allocate_exact_size(vec2(64.0, 15.0), egui::Sense::hover());
                ui.painter().rect_filled(rr, 1.0, t.counter_bg);
                let (_, typed) = editable_readout(
                    ui,
                    rr,
                    ui.scope_id().with(("output_volume_value", doc, id.0)),
                    Readout {
                        name: &format!("{name} output volume"),
                        display: &db_text(volume),
                        edit_initial: &format!("{volume:.1}"),
                        parse: parse_db,
                        reset: 0.0,
                    },
                );
                if let Some(db) = typed {
                    app.move_track_fader(id, db, false);
                }
            });
        });
    open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MainWindow, Services};
    use egui_kittest::{Harness, kittest::Queryable};

    /// The demo session in the Edit window with the I/O column shown and Kick tall enough for its
    /// Output row; returns the harness and Kick's id.
    fn edit_window_with_io() -> (Harness<'static, SoundApp>, TrackId) {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        app.run("view.edit_io", json!({})).unwrap();
        app.run("track.height", json!({"tracks": ["Kick"], "height": "medium"})).unwrap();
        let kick = app.engine.session().track_by_name("Kick").unwrap().id;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(4);
        (h, kick)
    }

    fn kick_mixer(h: &Harness<'_, SoundApp>, kick: TrackId) -> soundcraft_model::Mixer {
        h.state().engine.session().track(kick).unwrap().mixer.clone()
    }

    fn surround_fixture() -> (Harness<'static, SoundApp>, TrackId, TrackId) {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat};

        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("setup.main_format", json!({"format": "5.1"})).unwrap();
        let session = app.engine.session_mut();
        let target = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Surround fixture"));
        let other = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unrelated track"));
        let signal = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.25; 256]] };
        let source = soundcraft_engine::io::add_source(session, "Generated surround signal", signal, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Signal", source, 0, 0, 256);
        soundcraft_engine::edit::place_clip(session, target, clip);
        app.run("track.height", json!({"tracks": [target], "height": "medium"})).unwrap();
        app.run("view.edit_io", json!({})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Output window for Surround fixture").click();
        h.run_steps(3);
        (h, target, other)
    }

    fn surround_frame(app: &SoundApp) -> Vec<f32> {
        let session = app.engine.session();
        let mut mix = soundcraft_mix::MixEngine::new(session.sample_rate.hz() as f32, 256);
        let mut channels = vec![vec![0.0; 256]; session.main_format().channels()];
        mix.render(session, 0, 256, &mut channels);
        channels.into_iter().map(|channel| channel[128]).collect()
    }

    fn type_surround_level(h: &mut Harness<'_, SoundApp>, label: &str, value: &str) {
        let p = h.get_by_label(label).rect().center();
        h.hover_at(p);
        h.step();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.event(egui::Event::Text(value.into()));
        h.step();
        h.event(egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }

    #[test]
    fn floating_surround_position_changes_the_target_pcm_and_mixer_strip() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, target, other) = surround_fixture();
        type_surround_level(&mut h, "Center contribution for Surround fixture, Output window", "100");
        let original_other = kick_mixer(&h, other);
        let before = surround_frame(h.state());
        let panner = h.get_by_label("Surround position for Surround fixture, Output window").rect();
        let to = egui::pos2(panner.right() - 10.0, panner.top() + 10.0);
        h.hover_at(to);
        h.step();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        let pan = kick_mixer(&h, target).surround.unwrap();
        assert!(pan.x > 0.5);
        let after = surround_frame(h.state());
        assert!(after[1] > before[1] && after[2] < before[2]);
        assert_eq!(kick_mixer(&h, other), original_other);
        h.state_mut().ui.window = MainWindow::Mix;
        h.run_steps(4);
        let label = "Surround position for Surround fixture, Mix strip";
        let value = crate::localized_format!("Horizontal {x}, depth {y}", x = (pan.x * 100.0).round(), y = (pan.y * 100.0).round());
        assert_eq!(h.get_by_label(label).value().as_deref(), Some(value.as_str()));
    }

    #[test]
    fn snapping_to_a_rear_speaker_moves_pcm_and_preserves_the_floor_snap_height() {
        use soundcraft_model::{ChannelFormat, Speaker};

        let _palette = crate::theme::lock_test_palette();
        let (mut h, target, other) = surround_fixture();
        h.state_mut().run("setup.main_format", json!({"format":"7.1.4"})).unwrap();
        h.state_mut().run("mix.surround_pan", json!({"track":target,"x":0.7,"y":0.7,"z":0.3})).unwrap();
        h.run_steps(4);
        let initial = kick_mixer(&h, target).surround.unwrap();
        let unaffected = kick_mixer(&h, other);
        let before = surround_frame(h.state());
        let at = h.get_by_label("Surround position for Surround fixture, Output window").rect().center();
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Snap to Lrs").click();
        h.run_steps(3);
        let format = ChannelFormat::from_id("7.1.4").unwrap();
        let speakers = crate::mix_window::panner_speakers(format);
        let rear = speakers.iter().find(|speaker| speaker.label == "Lrs").unwrap();
        let position = kick_mixer(&h, target).surround.unwrap();
        assert_eq!((position.x, position.y, position.z), (rear.x, rear.y, initial.z));
        let channel = format.speakers().iter().position(|speaker| *speaker == Speaker::Lrs).unwrap();
        let after = surround_frame(h.state());
        assert!(after[channel].abs() > 0.12 && after[channel].abs() > before[channel].abs() + 0.10);
        assert_eq!(kick_mixer(&h, other), unaffected);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(kick_mixer(&h, target).surround, Some(initial));
    }

    #[test]
    fn shift_drag_locks_a_surround_axis_and_an_ordinary_drag_moves_both() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, target, _) = surround_fixture();
        h.state_mut().run("mix.surround_pan", json!({"track":target,"x":-0.35,"y":0.25})).unwrap();
        h.run_steps(2);
        let panel = h.get_by_label("Surround position for Surround fixture, Output window").rect();
        let half = panel.width() * 0.5 - 6.0;
        let at_position = |x: f32, y: f32| panel.center() + egui::vec2(x * half, -y * half);
        let drag = |h: &mut Harness<'_, SoundApp>, from: egui::Pos2, moves: [egui::Vec2; 2], modifiers| {
            h.event(egui::Event::ModifiersChanged(modifiers));
            h.event(egui::Event::PointerMoved(from));
            h.step();
            h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers });
            h.step();
            for travel in moves {
                h.event(egui::Event::PointerMoved(from + travel));
                h.step();
            }
            h.event(egui::Event::PointerButton { pos: from + moves[1], button: egui::PointerButton::Primary, pressed: false, modifiers });
            h.run_steps(2);
        };
        let start = at_position(-0.35, 0.25);
        drag(&mut h, start, [egui::vec2(18.0, 9.0), egui::vec2(25.0, 32.0)], egui::Modifiers::SHIFT);
        let horizontal = kick_mixer(&h, target).surround.unwrap();
        assert!(horizontal.x > 0.15);
        assert_eq!(horizontal.y, 0.25);
        drag(&mut h, at_position(horizontal.x, horizontal.y), [egui::vec2(4.0, -10.0), egui::vec2(9.0, -18.0)], egui::Modifiers::SHIFT);
        let depth = kick_mixer(&h, target).surround.unwrap();
        assert_eq!(depth.x, horizontal.x);
        assert!(depth.y > 0.6);
        drag(&mut h, at_position(depth.x, depth.y), [egui::vec2(-8.0, 8.0), egui::vec2(-18.0, 17.0)], egui::Modifiers::NONE);
        let free = kick_mixer(&h, target).surround.unwrap();
        assert!(free.x < depth.x - 0.3 && free.y < depth.y - 0.3);
    }

    #[test]
    fn surround_center_control_switches_to_phantom_center_and_survives_reopen() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, target, _) = surround_fixture();
        type_surround_level(&mut h, "Center contribution for Surround fixture, Output window", "100");
        let before = surround_frame(h.state());
        type_surround_level(&mut h, "Center contribution for Surround fixture, Output window", "0");
        let after = surround_frame(h.state());
        let pan = kick_mixer(&h, target).surround.unwrap();
        assert_eq!((pan.x, pan.y), (0.0, 1.0));
        assert_eq!(pan.center, 0.0);
        assert!(after[2] < before[2] && after[0] > before[0] && after[1] > before[1]);
        let (bytes, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
        let reopened = h.state_mut();
        soundcraft_engine::io::open_session_bytes(&mut reopened.engine, "Surround.scraftz", &bytes).unwrap();
        assert_eq!(surround_frame(reopened), after);
    }

    #[test]
    fn surround_lfe_control_only_changes_its_channel_and_is_hidden_without_lfe() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, target, _) = surround_fixture();
        let label = "LFE level for Surround fixture, Output window";
        let before = surround_frame(h.state());
        type_surround_level(&mut h, label, "-6");
        let after = surround_frame(h.state());
        assert_eq!(kick_mixer(&h, target).surround.unwrap().lfe_db, -6.0);
        assert!(after[3] > before[3] + 0.1);
        for channel in [0, 1, 2, 4, 5] {
            assert_eq!(before[channel], after[channel]);
        }
        h.state_mut().run("setup.main_format", json!({"format": "5.0"})).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label(label).is_none());
        assert!(h.query_by_label("Center contribution for Surround fixture, Output window").is_some());
    }

    /// Drags the pointer from `from` by `dy` points with the primary button held.
    fn drag(h: &mut Harness<'_, SoundApp>, from: egui::Pos2, dy: f32) {
        use egui::{Event, Modifiers, PointerButton};
        h.input_mut().events.push(Event::PointerMoved(from));
        h.step();
        h.input_mut().events.push(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.step();
        for i in 1..=10 {
            h.input_mut().events.push(Event::PointerMoved(from + egui::vec2(0.0, dy * i as f32 / 10.0)));
            h.step();
        }
        let to = from + egui::vec2(0.0, dy);
        h.input_mut().events.push(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.step();
    }

    /// Opens Kick's Output window, clicks its volume readout and replaces the text with `text`,
    /// leaving the draft open (not committed).
    fn open_kick_and_type_volume(h: &mut Harness<'_, SoundApp>, text: &str) {
        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        let fader = h.get_by_label("Kick output level").rect();
        // The volume readout sits just below the fader.
        let readout = egui::pos2(fader.center().x, fader.bottom() + 10.0);
        h.input_mut().events.push(egui::Event::PointerMoved(readout));
        h.step();
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: readout,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
        }
        h.run_steps(1);
        assert!(h.query_by_label("Kick output volume").is_some(), "clicking the readout starts editing");
        // Replace the initial text, as a user typing a new value does.
        h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.event(egui::Event::Text(text.into()));
        h.run_steps(2);
    }

    /// #1392: the fader button beside Kick's Output selector opens Kick's Output window, whose
    /// controls edit Kick; it stays in the Edit window, and a second click closes the window.
    #[test]
    fn the_output_fader_button_opens_the_tracks_output_window() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        assert!(h.query_by_label("Kick output level").is_none(), "no Output window before the click");
        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.output_windows, [kick]);
        assert_eq!(h.state().ui.window, MainWindow::Edit, "the Mix window did not take over");

        let before = kick_mixer(&h, kick);
        let fader = h.get_by_label("Kick output level").rect();
        drag(&mut h, fader.center(), -40.0);
        let after = kick_mixer(&h, kick);
        assert!(after.volume_db > before.volume_db + 0.5, "dragging the fader up raised Kick: {} -> {}", before.volume_db, after.volume_db);

        h.get_by_label("Kick output mute").click();
        h.run_steps(2);
        assert_eq!(kick_mixer(&h, kick).mute, !before.mute, "Mute toggles Kick");
        h.get_by_label("Kick output solo").click();
        h.run_steps(2);
        assert_eq!(kick_mixer(&h, kick).solo, !before.solo, "Solo toggles Kick");

        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        assert!(h.state().ui.output_windows.is_empty(), "a second click closes it");
        assert!(h.query_by_label("Kick output level").is_none());
    }

    #[test]
    fn shift_drag_moves_one_grouped_fader_and_the_next_gesture_relinks_it() {
        use egui::{Event, Modifiers, PointerButton};

        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        let app = h.state_mut();
        let snare = app.engine.session().track_by_name("Snare").unwrap().id;
        app.run("mix.volume", json!({"track": kick, "db": -10.0})).unwrap();
        app.run("mix.volume", json!({"track": snare, "db": -18.0})).unwrap();
        app.run("track.group", json!({"tracks": [kick, snare], "mix_controls": ["volume"]})).unwrap();
        let groups = app.engine.session().groups.clone();
        let levels = |app: &SoundApp| [kick, snare].map(|id| app.engine.session().track(id).unwrap().mixer.volume_db);
        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);

        let from = h.get_by_label("Kick output level").rect().center();
        h.input_mut().events.extend([
            Event::ModifiersChanged(Modifiers::SHIFT),
            Event::PointerMoved(from),
            Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::SHIFT },
        ]);
        h.step();
        h.event(Event::PointerMoved(from - egui::vec2(0.0, 12.0)));
        h.step();
        let first = levels(h.state());
        assert!(first[0] > -10.0 && first[1] == -18.0);
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        let end = from - egui::vec2(0.0, 18.0);
        h.event(Event::PointerMoved(end));
        h.step();
        h.event(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.step();
        let isolated = levels(h.state());
        assert!(isolated[0] > first[0] && isolated[1] == -18.0);
        assert_eq!(h.state().engine.session().groups, groups);

        let from = h.get_by_label("Kick output level").rect().center();
        drag(&mut h, from, 10.0);
        let linked = levels(h.state());
        assert!(linked[0] < isolated[0] - 0.1);
        assert!(((linked[1] - isolated[1]) - (linked[0] - isolated[0])).abs() < 1e-5);
        assert_eq!(h.state().engine.session().groups, groups);
    }

    #[test]
    fn floating_output_destination_updates_the_track_selector_and_preserves_the_fader() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        let app = h.state_mut();
        app.run("mix.new_bus", json!({"name": "Output destination test bus"})).unwrap();
        app.run("mix.volume", json!({"track": kick, "db": -6.0})).unwrap();
        app.run("automation.set_point", json!({"track": kick, "at": 1200, "param": "volume", "value": -12.0})).unwrap();
        let before = app.engine.session_arc();
        let old = before.track(kick).unwrap();
        let bus = before.bus_by_name("Output destination test bus").unwrap().id;

        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        h.get_by_label("Output destination for Kick").click();
        h.run_steps(2);
        h.get_by_label("Output destination test bus").click();
        h.run_steps(2);
        assert_eq!(h.get_by_label("Output destination for Kick").value().as_deref(), Some("Output destination test bus"));
        assert_eq!(h.get_by_label("Output for Kick").value().as_deref(), Some("Output destination test bus"));

        h.state_mut().ui.window = MainWindow::Mix;
        h.state_mut().ui.mix_views.push("io".into());
        h.run_steps(2);
        assert_eq!(h.get_by_label("Output for Kick").value().as_deref(), Some("Output destination test bus"));

        let app = h.state_mut();
        let current = app.engine.session().track(kick).unwrap();
        let mut expected = old.mixer.clone();
        expected.output = soundcraft_model::Route::Bus(bus);
        assert_eq!(current.mixer, expected);
        assert_eq!(current.automation, old.automation);
        assert_eq!(app.ui.output_windows, [kick]);
        assert!(app.engine.undo());
        assert_eq!(app.engine.session().track(kick).unwrap().mixer, old.mixer);
    }

    #[test]
    fn floating_output_deactivation_retains_its_destination_and_automation() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        let app = h.state_mut();
        app.run("track.output", json!({"track": kick, "output": "Output assignment test"})).unwrap();
        app.run("automation.set_point", json!({"track": kick, "at": 1200, "param": "volume", "value": -12.0})).unwrap();
        let original = app.engine.session().track(kick).unwrap().clone();

        h.run_steps(2);
        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        for (action, display, active) in [
            ("Deactivate Output Assignment", "Output assignment test (inactive)", false),
            ("Activate Output Assignment", "Output assignment test", true),
        ] {
            h.get_by_label("Output destination for Kick").click();
            h.run_steps(2);
            h.get_by_label(action).click();
            h.run_steps(2);
            assert_eq!(h.get_by_label("Output for Kick").value().as_deref(), Some(display));
            assert_eq!(h.get_by_label("Output destination for Kick").value().as_deref(), Some(display));
            let session = h.state().engine.session();
            assert_eq!(!session.edit.flag(&soundcraft_model::inactive_output_flag(kick)), active);
            let current = session.track(kick).unwrap();
            assert_eq!(current.mixer, original.mixer);
            assert_eq!(current.automation, original.automation);
        }
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert!(h.state().engine.session().edit.flag(&soundcraft_model::inactive_output_flag(kick)));
    }

    #[test]
    fn separate_output_windows_keep_each_tracks_controls_available() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        h.state_mut().run("track.height", json!({"tracks": ["Snare"], "height": "medium"})).unwrap();
        h.run_steps(2);
        let snare = h.state().engine.session().track_by_name("Snare").unwrap().id;
        let kick_before = kick_mixer(&h, kick);
        let snare_before = kick_mixer(&h, snare);

        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        h.get_by_label("Output window for Snare").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.output_windows, [kick, snare]);
        assert!(h.query_by_label("Kick output level").is_some());
        assert!(h.query_by_label("Snare output level").is_some());

        h.get_by_label("Kick output mute").click();
        h.run_steps(2);
        h.get_by_label("Snare output solo").click();
        h.run_steps(2);
        let mut kick_expected = kick_before;
        kick_expected.mute = !kick_expected.mute;
        let mut snare_expected = snare_before;
        snare_expected.solo = !snare_expected.solo;
        assert_eq!(kick_mixer(&h, kick), kick_expected);
        assert_eq!(kick_mixer(&h, snare), snare_expected);

        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.output_windows, [snare]);
        assert!(h.query_by_label("Kick output level").is_none());
        assert!(h.query_by_label("Snare output level").is_some());
        h.get_by_label("Snare output solo").click();
        h.run_steps(2);
        snare_expected.solo = !snare_expected.solo;
        assert_eq!(kick_mixer(&h, snare), snare_expected);
        assert_eq!(kick_mixer(&h, kick), kick_expected);
    }

    /// Escape closes the Output window, and so does deleting its track.
    #[test]
    fn escape_or_deleting_the_track_closes_the_output_window() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.output_windows, [kick]);
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.state().ui.output_windows.is_empty(), "Escape closes it");

        h.get_by_label("Output window for Kick").click();
        h.run_steps(2);
        h.state_mut().run("track.delete", json!({"tracks": [kick.0]})).unwrap();
        h.run_steps(2);
        assert!(h.state().ui.output_windows.is_empty(), "the window closes with its track");
    }

    /// Kick's unfinished readout edit remains tied to Kick while Snare's controls open.
    #[test]
    fn a_typed_readout_value_does_not_follow_the_window_to_another_track() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, _) = edit_window_with_io();
        h.state_mut().run("track.height", json!({"tracks": ["Snare"], "height": "medium"})).unwrap();
        h.run_steps(2);
        let snare = h.state().engine.session().track_by_name("Snare").unwrap().id;
        let snare_db = |h: &Harness<'_, SoundApp>| h.state().engine.session().track(snare).unwrap().mixer.volume_db;
        let snare_before = snare_db(&h);

        open_kick_and_type_volume(&mut h, "-20");

        h.state_mut().ui.output_windows.push(snare);
        h.run_steps(3);
        assert!(h.query_by_label("Snare output volume").is_none(), "Snare's readout is not being edited");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(snare_db(&h), snare_before, "Kick's draft did not reach Snare");
    }

    /// Opening another session retires the Output window and its draft, also when the new
    /// session has a track with the same id: here a fresh demo session, whose Kick has the old
    /// Kick's id. Enter does not commit the old draft to the new Kick, and reopening the window
    /// on the new Kick does not bring the draft back.
    #[test]
    fn opening_another_session_retires_the_output_window_and_its_draft() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        open_kick_and_type_volume(&mut h, "-20");

        h.state_mut().run("session.new", json!({"template": "demo"})).unwrap();
        assert_eq!(h.state().engine.session().track_by_name("Kick").unwrap().id, kick, "the new Kick reuses the id");
        let new_kick_db = kick_mixer(&h, kick).volume_db;
        h.run_steps(2);
        assert!(h.state().ui.output_windows.is_empty(), "the window closes with its session");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(kick_mixer(&h, kick).volume_db, new_kick_db, "the old draft did not reach the new Kick");

        h.state_mut().ui.output_windows.push(kick);
        // The new document gives this window a fresh ID, so egui sizes it before showing its controls.
        h.run_steps(2);
        assert!(h.query_by_label("Kick output level").is_some(), "the window is open on the new Kick");
        assert!(h.query_by_label("Kick output volume").is_none(), "the new Kick's readout is not being edited");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(kick_mixer(&h, kick).volume_db, new_kick_db);
    }

    /// Window > Close Window and Hide All Floating Windows close the Output window, as they close
    /// the other floating windows.
    #[test]
    fn close_window_and_hide_all_floating_windows_close_the_output_window() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        for command in ["window.close", "window.hide_floating"] {
            h.get_by_label("Output window for Kick").click();
            h.run_steps(2);
            assert_eq!(h.state().ui.output_windows, [kick], "{command}");
            h.state_mut().run(command, json!({})).unwrap();
            h.run_steps(2);
            assert!(h.state().ui.output_windows.is_empty(), "{command} closes it");
            assert!(h.query_by_label("Kick output level").is_none(), "{command}: the window is gone");
        }
    }

    #[test]
    fn closing_the_foreground_output_tool_preserves_its_sibling_and_settings() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = edit_window_with_io();
        let snare = h.state().engine.session().track_by_name("Snare").unwrap().id;
        h.state_mut().run("track.height", json!({"tracks": [snare], "height": "medium"})).unwrap();
        h.run_steps(2);
        for label in ["Output window for Kick", "Output window for Snare"] {
            h.get_by_label(label).click();
            h.run_steps(3);
        }
        assert_eq!(h.state().ui.output_windows, [kick, snare]);
        let snare_fader = h.get_by_label("Snare output level").rect();
        drag(&mut h, snare_fader.center(), -36.0);
        let snare_settings = kick_mixer(&h, snare);
        let solo = h.get_by_label("Kick output solo").rect().center();
        h.hover_at(solo);
        h.step();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: solo, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        assert_eq!(h.state().ui.output_windows, [kick, snare]);
        h.state_mut().run("window.close", json!({})).unwrap();
        h.run_steps(2);
        assert_eq!(h.state().ui.output_windows, [snare]);
        assert_eq!(h.state().ui.window, MainWindow::Edit);
        assert_eq!(kick_mixer(&h, snare), snare_settings);
        assert!(h.query_by_label("Kick output level").is_none());
        h.get_by_label("Snare output level");
    }
}
