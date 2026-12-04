use crate::SoundApp;
use crate::localization::{Arg, error_text, format_positional, text};
use serde_json::{Value, json};
use soundcraft_model::{SessionPosition, TrackId};

#[derive(Debug, Clone, Default)]
pub(super) struct Options {
    transition_ms: f64,
    result: Option<(u64, Result<Value, String>)>,
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.separator();
    ui.horizontal(|ui| {
        let label = text("Pre-transition Crossfade (ms)");
        ui.label(label);
        let input = egui::DragValue::new(&mut app.ops.beat_gap_fill.transition_ms).range(0.0..=1000.0).max_decimals(2);
        ui.add(input).accessible_name(label);
        if ui.button(text("Fill Beat Gaps")).clicked() {
            let result = app.run("event.beat_fill_gaps", json!({"transition_ms": app.ops.beat_gap_fill.transition_ms}));
            app.ops.beat_gap_fill.result = Some((app.doc_epoch, result));
        }
    });
    let Some((_, result)) = app.ops.beat_gap_fill.result.as_ref().filter(|(epoch, _)| *epoch == app.doc_epoch) else { return };
    match result {
        Ok(report) => show_report(app, ui, report),
        Err(message) => {
            ui.label(error_text(message));
        }
    }
}

fn show_report(app: &SoundApp, ui: &mut egui::Ui, report: &Value) {
    ui.label(format_positional("Gaps filled {} · Transitions {}", &[Arg::new(&report["filled"]), Arg::new(&report["transitions"])]));
    let Some(gaps) = report["unavailable"].as_array().filter(|gaps| !gaps.is_empty()) else { return };
    let session = app.engine.session();
    egui::ScrollArea::vertical().id_salt("beat_unfilled_gaps").max_height(106.0).show(ui, |ui| {
        for gap in gaps {
            let track = gap["track"].as_u64().and_then(|id| session.track(TrackId(id)));
            let name = track.map_or_else(|| text("Audio"), |track| &track.name);
            let position = |field: &str| session.format_timeline_position(gap[field].as_i64().unwrap_or(0), session.edit.main_counter);
            ui.label(format_positional(
                "Unfilled gap on {} from {} to {}. Insufficient source audio.",
                &[Arg::new(&name), Arg::new(&position("start")), Arg::new(&position("end"))],
            ));
        }
    });
}
