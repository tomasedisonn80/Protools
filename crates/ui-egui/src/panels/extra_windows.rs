//! Window menu extras: the Renderer (speaker layout of the main output with live levels and the
//! object tracks' positions), UI Customization, and auto-updating the active window configuration.

use crate::SoundApp;
use crate::theme::{Tokens, bold, regular};
use egui::{Sense, vec2};
use serde_json::{Value, json};
use soundcraft_model::{
    AutoParam, Route, Session, TrackKind,
    object_presentation::{ObjectPresentation, is_object},
    surround_height::HeightMode,
};

mod delivery_groups;
mod renderer_monitor;
pub(crate) mod renderer_returns;
mod renderer_scene;
mod renderer_switch;

/// How often an auto-updating configuration is refreshed (seconds).
const AUTO_UPDATE_SECS: f64 = 2.0;

#[derive(Debug, Clone)]
pub struct ExtraState {
    pub show_renderer: bool,
    renderer_view: renderer_scene::View,
    mute_renderer_beds: bool,
    mute_renderer_objects: bool,
    monitor_delivery_group: Option<u16>,
    pub show_ui_customization: bool,
    pub auto_update_config: bool,
    pub ui_scale: f32,
    pub tooltips: bool,
    last_auto_update: f64,
    applied: Option<(f32, bool)>,
}

impl Default for ExtraState {
    fn default() -> Self {
        Self {
            show_renderer: false,
            renderer_view: renderer_scene::View::default(),
            mute_renderer_beds: false,
            mute_renderer_objects: false,
            monitor_delivery_group: None,
            show_ui_customization: false,
            auto_update_config: false,
            ui_scale: 1.0,
            tooltips: true,
            last_auto_update: 0.0,
            applied: None,
        }
    }
}

impl ExtraState {
    /// The interface scale applied to the context last; 1 until one is applied.
    pub(crate) fn applied_scale(&self) -> f32 {
        self.applied.map_or(1.0, |(scale, _)| scale)
    }

    pub(crate) fn apply_renderer_monitor(&self, session: &mut std::sync::Arc<Session>) {
        if !self.mute_renderer_beds && !self.mute_renderer_objects && self.monitor_delivery_group.is_none() {
            return;
        }
        let session = std::sync::Arc::make_mut(session);
        let selected = self
            .monitor_delivery_group
            .filter(|group| soundcraft_model::delivery_groups::groups(&session.edit).iter().any(|candidate| candidate.id == *group));
        for track in &mut session.tracks {
            let object = is_object(&session.edit, track.id);
            let outside_group = selected.is_some_and(|group| {
                soundcraft_model::delivery_groups::supports(track.kind)
                    && soundcraft_model::delivery_groups::membership(&session.edit, track.id) != Some(group)
            });
            let muted = if outside_group {
                true
            } else if object {
                self.mute_renderer_objects
            } else {
                // Bus-only returns forward input that has already been filtered at its source.
                self.mute_renderer_beds
                    && (matches!(track.kind, TrackKind::Audio | TrackKind::Instrument)
                        || track.kind == TrackKind::Aux && matches!(track.mixer.input, Route::Hardware(_)))
            };
            if muted && track.kind != TrackKind::Master {
                track.mixer.mute = true;
                track.automation.retain(|lane| lane.param != AutoParam::Mute);
            }
        }
    }
}

/// UI commands handled here (`window.renderer`, `window.ui_customization`, `window.config_auto_update`).
pub fn run(app: &mut SoundApp, id: &str, p: &Value) -> Option<Value> {
    let flag = |v: &mut bool| {
        *v = p.get("value").and_then(Value::as_bool).unwrap_or(!*v);
        json!({"value": *v})
    };
    Some(match id {
        "window.renderer" => flag(&mut app.extra.show_renderer),
        "window.ui_customization" => flag(&mut app.extra.show_ui_customization),
        "window.config_auto_update" => flag(&mut app.extra.auto_update_config),
        _ => return None,
    })
}

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    auto_update(app, ctx);
    renderer(app, ctx);
    ui_customization(app, ctx);
    apply_customization(app, ctx);
}

fn apply_customization(app: &mut SoundApp, ctx: &egui::Context) {
    let reduce = match app.ui.reduce_visual_effects {
        crate::preferences::ReduceVisualEffects::Never => false,
        crate::preferences::ReduceVisualEffects::Playback => app.is_playing(),
        crate::preferences::ReduceVisualEffects::Always => true,
    };
    let want = (app.extra.ui_scale.clamp(0.75, 1.5), reduce);
    // Rescaling mid-drag would move the Interface scale slider out from under the pointer.
    if app.extra.applied == Some(want) || ctx.input(|i| i.pointer.any_down()) {
        return;
    }
    // Only touch the zoom once the user has changed it, so platform scaling stays untouched.
    if app.extra.applied.is_some() || (want.0 - 1.0).abs() > f32::EPSILON {
        ctx.set_zoom_factor(want.0);
    }
    ctx.global_style_mut(|s| s.animation_time = if want.1 { 0.0 } else { 1.0 / 12.0 });
    app.extra.applied = Some(want);
}

fn auto_update(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.extra.auto_update_config
        || app.layout_history.active(app.ui.configurations.len()).is_none()
        || ctx.input(|input| input.pointer.any_down())
    {
        return;
    }
    let now = ctx.input(|i| i.time);
    if now - app.extra.last_auto_update >= AUTO_UPDATE_SECS {
        app.extra.last_auto_update = now;
        let _ = crate::menus::run_ui_command(app, "window.config_update", &json!({}));
    }
}

fn renderer_monitor_controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    let text = crate::localization::text;
    let changed = ui
        .horizontal_wrapped(|ui| {
            let beds = ui.checkbox(&mut app.extra.mute_renderer_beds, text("Mute Beds")).changed();
            let objects = ui.checkbox(&mut app.extra.mute_renderer_objects, text("Mute Objects")).changed();
            let groups = soundcraft_model::delivery_groups::groups(&app.engine.session().edit)
                .into_iter()
                .map(|group| (group.id, group.name.to_owned()))
                .collect::<Vec<_>>();
            let mut selected = app.extra.monitor_delivery_group.clone();
            if selected.is_some_and(|group| !groups.iter().any(|(id, _)| *id == group)) {
                selected = None;
            }
            let before = selected;
            let chosen_label = selected.map_or_else(
                || text("All").to_owned(),
                |group| groups.iter().find(|(id, _)| *id == group).map_or_else(String::new, |(_, name)| name.clone()),
            );
            egui::ComboBox::from_label(text("Delivery Group")).selected_text(chosen_label).show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, text("All"));
                for (id, name) in &groups {
                    ui.selectable_value(&mut selected, Some(*id), name);
                }
            });
            app.extra.monitor_delivery_group = selected;
            beds || objects || before != selected
        })
        .inner;
    if changed {
        app.refresh_playback_monitor();
    }
}

/// Per-input status from the live bus meters and authored routes. An input with a routed track or
/// a meter entry is connected; one with neither is disconnected but keeps its address for recall.
fn renderer_input_status(app: &SoundApp, ui: &mut egui::Ui) {
    let text = crate::localization::text;
    let session = app.engine.session();
    use soundcraft_model::renderer_inputs;
    let inputs: Vec<_> = renderer_inputs::inputs(session).collect();
    let switched_beds = renderer_inputs::switch_tracks(session)
        .filter_map(|track| {
            (!renderer_inputs::switch_lane(session, track).is_empty() && session.track(track).is_some_and(|track| !track.inactive))
                .then(|| renderer_inputs::switch_bed(session, track))
                .flatten()
        })
        .collect::<std::collections::HashSet<_>>();
    if inputs.is_empty() {
        return;
    }
    ui.label(egui::RichText::new(text("Renderer Inputs")).small());
    for (address, bus) in inputs {
        let routed =
            switched_beds.contains(&bus.id) || session.tracks.iter().any(|track| !track.inactive && track.mixer.output == Route::Bus(bus.id));
        let meter = app.meter_snapshot.busses.get(&bus.id);
        let connected = routed || meter.is_some();
        let level = meter.map_or(0.0, |meter| meter.peaks.iter().copied().fold(0.0f32, f32::max));
        let state = if !connected { text("Disconnected").to_string() } else { format!("{level:.1}") };
        ui.horizontal(|ui| {
            ui.monospace(format!("{address} · {}", bus.name));
            let response = ui.label(egui::RichText::new(&state).color(if connected { Tokens::current().text } else { Tokens::current().text_dim }));
            let readout = format!("{address} · {}: {state}", bus.name);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &readout));
        });
    }
}

fn renderer_input_controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    let text = crate::localization::text;
    if ui.button(text("Create Renderer Inputs")).clicked() {
        let _ = app.run("setup.create_renderer_inputs", json!({}));
    }
    let selected = app.engine.header_tracks();
    let [track_id] = selected.as_slice() else { return };
    let session = app.engine.session();
    let Some(track) =
        session.track(*track_id).filter(|track| track.kind.is_audio_path() && track.kind != TrackKind::Master && (1..=2).contains(&track.channels()))
    else {
        return;
    };
    let inputs: Vec<_> = soundcraft_model::renderer_inputs::inputs(session)
        .filter(|(address, bus)| *address > 0 && bus.format.channels() == track.channels())
        .collect();
    if inputs.is_empty() {
        return;
    }
    let selected = inputs.iter().find_map(|(address, bus)| (track.mixer.output == Route::Bus(bus.id)).then_some(*address));
    let display =
        inputs.iter().find_map(|(address, bus)| (selected == Some(*address)).then_some(bus.name.as_str())).unwrap_or_else(|| text("Main Mix"));
    let mut next = selected;
    egui::ComboBox::from_label(text("Renderer Object Output")).selected_text(display).show_ui(ui, |ui| {
        ui.selectable_value(&mut next, None, text("Main Mix"));
        for (address, bus) in &inputs {
            ui.selectable_value(&mut next, Some(*address), format!("{address} · {}", bus.name));
        }
    });
    let owner = selected.and_then(|address| soundcraft_model::renderer_inputs::object_controller(session, address));
    let key = ui.scope_id().with(("share_renderer_object", track.id));
    let mut shared = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or_default();
    if ui.checkbox(&mut shared, text("Share Object Audio")).changed() {
        ui.data_mut(|data| data.insert_temp(key, shared));
    }
    let promote = selected.is_some() && owner != Some(*track_id) && ui.button(text("Make Metadata Controller")).clicked();
    if owner == Some(*track_id) {
        ui.label(text("Object Metadata Controller"));
    }
    if next != selected {
        let _ = app.run("mix.assign_renderer_object", json!({"track":track_id,"address":next,"shared":shared}));
    } else if promote {
        let _ = app.run("mix.renderer_object_controller", json!({"track":track_id}));
    }
    renderer_switch::controls(app, ui, *track_id);
}

#[cfg(not(target_arch = "wasm32"))]
fn renderer_link_controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    let actions = app.renderer_link.show(ui, app.engine.session(), app.engine.transport.playing);
    if let Some(inputs) = actions.import
        && let Ok(report) = app.run("setup.import_renderer_inputs", json!({"inputs":inputs}))
    {
        app.renderer_link.record_import(&report);
    }
    app.receive_renderer_positions(actions.positions);
}

fn renderer(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.extra.show_renderer;
    if !open {
        #[cfg(not(target_arch = "wasm32"))]
        app.renderer_link.disarm_motion();
        return;
    }
    let t = Tokens::current();
    let session = app.engine.session();
    let monitor = soundcraft_model::renderer_monitor::bus(session);
    let fmt = monitor.map_or_else(|| session.main_format(), |bus| bus.format);
    let peaks = if app.player.is_some() {
        monitor.and_then(|bus| app.meter_snapshot.busses.get(&bus.id)).unwrap_or(&app.meter_snapshot.main).peaks.clone()
    } else {
        Vec::new()
    };
    let objects: Vec<renderer_scene::Object> = app
        .engine
        .session()
        .tracks
        .iter()
        .filter(|track| {
            let session = app.engine.session();
            if track.kind == TrackKind::Master || !is_object(&session.edit, track.id) {
                return false;
            }
            if let Route::Bus(bus) = track.mixer.output
                && let Some(address) = soundcraft_model::renderer_inputs::object_address(session, bus)
            {
                soundcraft_model::renderer_inputs::object_controller(session, address) == Some(track.id)
            } else {
                true
            }
        })
        .map(|tr| {
            let sp = soundcraft_model::surround_automation::SurroundLane::read_position(tr, &app.engine.session().edit, app.position());
            let mode = HeightMode::read(&app.engine.session().edit, tr.id);
            let extent = ObjectPresentation::read(&app.engine.session().edit, tr.id).extent;
            renderer_scene::Object { name: tr.name.clone(), position: [sp.x, sp.y, mode.elevation(sp)], extent }
        })
        .collect();
    egui::Window::new(egui::RichText::new(crate::localization::text("Renderer")).font(bold(13.0)))
        .id(egui::Id::unique("Renderer"))
        .open(&mut open)
        .default_size(vec2(380.0, 440.0))
        .resizable(true)
        .show(ctx, |ui| {
            ui.label(egui::RichText::new(crate::localized_format!("Monitor output: {}", fmt.label())).font(regular(11.0)).color(t.text));
            renderer_input_status(app, ui);
            app.extra.renderer_view.controls(ui);
            renderer_monitor_controls(app, ui);
            renderer_monitor::source_controls(app, ui);
            renderer_monitor::controls(app, ui);
            renderer_input_controls(app, ui);
            renderer_returns::show(app, ui);
            delivery_groups::show(app, ui);
            #[cfg(not(target_arch = "wasm32"))]
            renderer_link_controls(app, ui);
            ui.collapsing(crate::localization::text("Program Stereo Downmix"), |ui| {
                renderer_monitor::program_downmix_controls(app, ui);
            });
            let side = ui.available_width().clamp(60.0, 360.0);
            let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
            app.extra.renderer_view.paint(&ui.painter_at(rect), rect, fmt, &peaks, &objects);
            ui.add_space(4.0);
            if objects.is_empty() {
                ui.label(
                    egui::RichText::new(crate::localization::text(
                        "No object tracks. Use the Object view in the Mix window to route tracks as objects.",
                    ))
                    .small()
                    .color(t.text_dim),
                );
            } else {
                ui.label(egui::RichText::new(crate::localized_format!("{} object track(s)", objects.len())).small().color(t.text_dim));
            }
        });
    app.extra.show_renderer = open;
}

/// Appearance window: interface scale, reduce visual effects, theme, language, auto-update configuration and Reset.
fn ui_customization(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.extra.show_ui_customization;
    if !open {
        return;
    }
    let language = app.ui.language;
    egui::Window::new(egui::RichText::new(crate::localization::text("Appearance")).font(bold(13.0)))
        .id(egui::Id::unique("Appearance"))
        .open(&mut open)
        .default_size(vec2(320.0, 210.0))
        .resizable(false)
        .show(ctx, |ui| {
            // Each control carries its own visible label, which is also its accessible name. A
            // label in a neighbouring grid cell is only painted text: a screen reader (and the
            // kittest accessibility check) would see an unnamed slider, checkbox or combo box.
            ui.add(
                egui::Slider::new(&mut app.extra.ui_scale, 0.75..=1.5)
                    .step_by(0.05)
                    .custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
                    .text(crate::localization::text("Interface scale")),
            );
            let mut chosen_effects = None;
            egui::ComboBox::from_label(crate::localization::text("Reduce visual effects"))
                .selected_text(crate::localization::text(app.ui.reduce_visual_effects.label()))
                .show_ui(ui, |ui| {
                    for mode in crate::preferences::ReduceVisualEffects::ALL {
                        if ui.selectable_label(app.ui.reduce_visual_effects == mode, crate::localization::text(mode.label())).clicked() {
                            chosen_effects = Some(mode);
                        }
                    }
                });
            if let Some(mode) = chosen_effects {
                let _ = app.run("ui.reduce_visual_effects", json!({"mode": mode.id()}));
            }
            let mut selected_language = None;
            egui::ComboBox::from_label(crate::localization::text("Language"))
                .selected_text(crate::localization::text(language.native_name()))
                .show_ui(ui, |ui| {
                    for choice in crate::localization::Language::ALL {
                        if ui.selectable_label(language == choice, crate::localization::text(choice.native_name())).clicked() {
                            selected_language = Some(choice);
                        }
                    }
                });
            if let Some(choice) = selected_language {
                let _ = app.run("ui.language", json!({"language": choice.id()}));
            }
            let mut chosen = None;
            egui::ComboBox::from_label(crate::localization::text("Theme")).selected_text(crate::localization::text(app.ui.theme.label())).show_ui(
                ui,
                |ui| {
                    for mode in crate::theme::ThemeMode::ALL {
                        if ui.selectable_label(app.ui.theme == mode, crate::localization::text(mode.label())).clicked() {
                            chosen = Some(mode);
                        }
                    }
                },
            );
            if let Some(mode) = chosen {
                let _ = app.run("ui.theme", json!({"mode": mode.id()}));
            }
            crate::widgets::checkbox(ui, &mut app.extra.auto_update_config, crate::localization::text("Auto-update configuration"));
            ui.add_space(4.0);
            if ui.button(crate::localization::text("Reset")).clicked() {
                app.extra.ui_scale = 1.0;
                let _ = app.run("ui.reduce_visual_effects", json!({"mode": "never"}));
                let _ = app.run("ui.theme", json!({"mode": crate::theme::ThemeMode::default().id()}));
            }
        });
    app.extra.show_ui_customization = open;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_model::{Clip, FileFormat, Speaker};
    use soundcraft_time::Range;

    #[test]
    fn renderer_inputs_show_a_live_level_and_a_disconnected_input_separately() {
        let mut engine = Engine::default();
        engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
        engine.execute("track.new", &json!({"name":"Object feed","format":"mono"})).unwrap();
        let track = engine.session().track_by_name("Object feed").unwrap().id;
        engine.execute("mix.assign_renderer_object", &json!({"track":track,"address":1})).unwrap();
        let live = soundcraft_model::renderer_inputs::inputs(engine.session()).find(|(address, _)| *address == 1).unwrap().1.id;
        let app = SoundApp::new(engine, None, Services::default());
        let mut app = app;
        app.meter_snapshot.busses.insert(live, soundcraft_mix::StripMeter { peaks: vec![0.5], ..Default::default() });
        let mut harness = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        harness.state_mut().run("window.renderer", json!({"value":true})).unwrap();
        harness.run_steps(4);
        assert!(harness.query_by_label("1 · Renderer Object 1: 0.5").is_some(), "the live input shows its level");
        assert!(harness.query_by_label("2 · Renderer Object 2: Disconnected").is_some(), "the unrouted input reports its state");
    }

    #[test]
    fn renderer_monitor_soloes_one_delivery_group_without_changing_delivery_data() {
        use soundcraft_model::delivery_groups;
        let mut engine = Engine::default();
        engine.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
        let mut ids = Vec::new();
        for (name, x) in [("Bed", -1.0), ("Object", 1.0)] {
            engine.execute("track.new", &json!({"name":name,"format":"mono"})).unwrap();
            let track = engine.session().track_by_name(name).unwrap().id;
            engine.execute("mix.surround_pan", &json!({"track":track,"x":x,"y":1.0})).unwrap();
            let session = engine.session_mut();
            let data = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 1024]] };
            let source = soundcraft_engine::io::add_source(session, name, data, None, FileFormat::Wav);
            let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 1024);
            session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
            ids.push(track);
        }
        delivery_groups::store(&mut engine.session_mut().edit, 1, "Bed group");
        delivery_groups::store(&mut engine.session_mut().edit, 2, "Object group");
        delivery_groups::assign(&mut engine.session_mut().edit, ids[0], Some(1));
        delivery_groups::assign(&mut engine.session_mut().edit, ids[1], Some(2));
        let authored = engine.session_arc();
        let mut monitored = engine.session_arc();
        let mut extra = ExtraState::default();
        extra.monitor_delivery_group = Some(1);
        extra.apply_renderer_monitor(&mut monitored);
        assert!(!monitored.track(ids[0]).unwrap().mixer.mute);
        assert!(monitored.track(ids[1]).unwrap().mixer.mute, "the other delivery group leaves the monitor");
        assert_eq!(engine.session(), authored.as_ref(), "the delivery document is untouched");
        let output = soundcraft_mix::render_range(&monitored, Range::new(0, 1024), 128);
        let speakers = monitored.main_format().speakers();
        let read = |speaker| output[speakers.iter().position(|item| *item == speaker).unwrap()][256];
        assert_eq!((read(Speaker::L), read(Speaker::R)), (0.5, 0.0));
    }

    #[test]
    fn the_renderer_delivery_group_selector_drives_the_monitor_solo() {
        use soundcraft_model::delivery_groups;
        let mut engine = Engine::default();
        delivery_groups::store(&mut engine.session_mut().edit, 1, "Bed group");
        delivery_groups::store(&mut engine.session_mut().edit, 2, "Object group");
        let app = crate::SoundApp::new(engine, None, Services::default());
        let mut harness = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(800.0, 400.0))
            .build_ui_state(|ui, app: &mut crate::SoundApp| renderer_monitor_controls(app, ui), app);
        harness.run_steps(3);
        harness.get_by_role_and_label(egui::Role::ComboBox, "Delivery Group").click();
        harness.run_steps(3);
        harness.get_by_label("Object group").click_accesskit();
        harness.run_steps(3);
        assert_eq!(harness.state().extra.monitor_delivery_group, Some(2), "the Renderer selector changes the monitored group");
    }

    #[test]
    fn renderer_mutes_bed_and_object_pcm_independently_without_changing_the_document() {
        let mut engine = Engine::default();
        engine.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
        for (name, x, level, object) in [("Bed stem", -1.0, 0.125, false), ("Dialogue object", 1.0, 0.25, true)] {
            engine.execute("track.new", &json!({"name":name,"format":"mono"})).unwrap();
            let track = engine.session().track_by_name(name).unwrap().id;
            engine.execute("mix.surround_pan", &json!({"track":track,"x":x,"y":1.0})).unwrap();
            let session = engine.session_mut();
            session.edit.set_flag(&format!("object.{track}"), object);
            let data = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 1024]] };
            let source = soundcraft_engine::io::add_source(session, name, data, None, FileFormat::Wav);
            let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 1024);
            session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        let authored = engine.session_arc();
        let app = SoundApp::new(engine, None, Services::default());
        let mut harness = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        harness.state_mut().run("window.renderer", json!({"value":true})).unwrap();
        harness.run_steps(4);
        let pcm = |app: &SoundApp| {
            let session = app.playback_session();
            let output = soundcraft_mix::render_range(&session, Range::new(0, 1024), 128);
            let speakers = session.main_format().speakers();
            let read = |speaker| output[speakers.iter().position(|item| *item == speaker).unwrap()][256];
            [read(Speaker::L), read(Speaker::R)]
        };
        assert_eq!(pcm(harness.state()), [0.125, 0.25]);
        harness.get_by_label("Mute Beds").click();
        harness.run_steps(2);
        assert_eq!(pcm(harness.state()), [0.0, 0.25]);
        harness.get_by_label("Mute Objects").click();
        harness.run_steps(2);
        assert_eq!(pcm(harness.state()), [0.0, 0.0]);
        harness.get_by_label("Mute Beds").click();
        harness.run_steps(2);
        assert_eq!(pcm(harness.state()), [0.125, 0.0]);
        assert_eq!(harness.state().engine.session(), authored.as_ref());
    }
}
