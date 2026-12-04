//! Window menu extras: the Renderer (speaker layout of the main output with live levels and the
//! object tracks' positions), UI Customization, and auto-updating the active window configuration.

use crate::SoundApp;
use crate::theme::{Tokens, bold, regular};
use egui::{Sense, vec2};
use serde_json::{Value, json};
use soundcraft_model::{
    TrackKind,
    object_presentation::{ObjectPresentation, is_object},
    surround_height::HeightMode,
};

mod renderer_scene;

/// How often an auto-updating configuration is refreshed (seconds).
const AUTO_UPDATE_SECS: f64 = 2.0;

#[derive(Debug, Clone)]
pub struct ExtraState {
    pub show_renderer: bool,
    renderer_view: renderer_scene::View,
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

fn renderer(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.extra.show_renderer;
    if !open {
        return;
    }
    let t = Tokens::current();
    let fmt = app.engine.session().main_format();
    let peaks: Vec<f32> = if app.player.is_some() { app.meter_snapshot.main.peaks.clone() } else { Vec::new() };
    let objects: Vec<renderer_scene::Object> = app
        .engine
        .session()
        .tracks
        .iter()
        .filter(|tr| tr.kind != TrackKind::Master && is_object(&app.engine.session().edit, tr.id))
        .map(|tr| {
            let sp = tr.mixer.surround.unwrap_or_default();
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
            ui.label(egui::RichText::new(crate::localized_format!("Main output: {}", fmt.label())).font(regular(11.0)).color(t.text));
            app.extra.renderer_view.controls(ui);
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
