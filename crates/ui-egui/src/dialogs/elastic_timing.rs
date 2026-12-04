use super::DialogCommand;
use crate::localization::text;
use serde_json::json;
use soundcraft_model::TrackId;

pub(super) fn show(ui: &mut egui::Ui, track: TrackId) -> (bool, Option<DialogCommand>) {
    ui.label(text("Keep the current clip timing or restore the original source timing?"));
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button(text("Cancel")).clicked() {
            return (false, None);
        }
        for (label, choice) in [("Keep Timing", "keep"), ("Restore Original Timing", "revert")] {
            if ui.button(text(label)).clicked() {
                let params = json!({"tracks": [track], "algorithm": "none", "on_disable": choice});
                return (false, Some(("track.elastic".into(), params)));
            }
        }
        (true, None)
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn disable_choices_dispatch_distinct_actions_and_cancel_dispatches_nothing() {
        let track = TrackId(42);
        for (label, choice) in [("Keep Timing", Some("keep")), ("Restore Original Timing", Some("revert")), ("Cancel", None)] {
            let mut harness = Harness::builder().build_ui_state(
                |ui, result: &mut (bool, Option<DialogCommand>)| {
                    if result.0 {
                        *result = show(ui, track);
                    }
                },
                (true, None),
            );
            harness.run_steps(2);
            harness.get_by_role_and_label(egui::Role::Button, label).click();
            harness.run_steps(2);
            assert_eq!(
                harness.state(),
                &(false, choice.map(|choice| ("track.elastic".into(), json!({"tracks": [track], "algorithm": "none", "on_disable": choice}))))
            );
        }
    }
}
