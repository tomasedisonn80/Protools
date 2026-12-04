use crate::{SoundApp, localization::text, theme::rgb};
use egui::{Role, Sense, StrokeKind, WidgetInfo, vec2};
use serde_json::json;
use soundcraft_model::TRACK_COLORS;

#[derive(Debug, Default)]
pub(crate) struct ColorPaletteState {
    holding: bool,
    swatch: Option<usize>,
}

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_color_palette;
    super::win(ctx, &mut open, "Color Palette", vec2(315.0, 150.0), |ui| {
        ui.checkbox(&mut app.color_palette.holding, text("Hold Swatch"));
        if !app.color_palette.holding {
            ui.label(text("Apply to selected tracks (Shift: selected clips)"));
        }
        ui.horizontal_wrapped(|ui| {
            for (index, &[r, g, b]) in TRACK_COLORS.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                let selected = app.color_palette.holding && app.color_palette.swatch == Some(index);
                let label = crate::localized_format!("Swatch {} RGB {}, {}, {}", index + 1, r, g, b);
                response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, &label));
                ui.painter().rect_filled(rect, 3.0, rgb([r, g, b]));
                if selected || response.has_focus() {
                    ui.painter().rect_stroke(rect, 3.0, ui.visuals().selection.stroke, StrokeKind::Outside);
                }
                if response.clicked() {
                    app.color_palette.swatch = Some(index);
                    if !app.color_palette.holding {
                        apply(app, index, ui.input(|input| input.modifiers.shift));
                    }
                }
            }
        });
        if app.color_palette.holding {
            held_actions(app, ui);
        }
        ui.separator();
        for (value, label) in [
            (&mut app.ui.track_tint, "Tint Amount"),
            (&mut app.ui.track_tint_brightness, "Tint Brightness"),
            (&mut app.ui.track_tint_saturation, "Tint Saturation"),
        ] {
            ui.add(egui::Slider::new(value, 0.0..=1.0).show_value(false).text(text(label)));
        }
    });
    app.ui.show_color_palette = open;
}

fn held_actions(app: &mut SoundApp, ui: &mut egui::Ui) {
    let edit = &app.engine.session().edit;
    let targets = [("Apply to Tracks", !app.engine.header_tracks().is_empty(), false), ("Apply to Clips", !edit.selected_clips.is_empty(), true)];
    ui.horizontal(|ui| {
        for (label, has_selection, clips) in targets {
            let swatch = app.color_palette.swatch;
            if ui.add_enabled(swatch.is_some() && has_selection, egui::Button::new(text(label))).clicked()
                && let Some(index) = swatch
            {
                apply(app, index, clips);
            }
        }
    });
}

fn apply(app: &mut SoundApp, index: usize, clips: bool) {
    let Some(color) = TRACK_COLORS.get(index) else { return };
    let command = if clips { "clip.color" } else { "track.color" };
    let _ = app.run(command, json!({"color": color}));
}
