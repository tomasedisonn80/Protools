use super::{SoundApp, Tokens, Ui, json};
use web_time::SystemTime;

const TIMESTAMPS_LABEL: &str = "Show Timestamps";

fn history_label(label: String, created: SystemTime, show_timestamps: bool) -> String {
    if !show_timestamps {
        return label;
    }
    let milliseconds = match created.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_millis()).ok(),
        Err(error) => i64::try_from(error.duration().as_millis()).ok().map(|elapsed| -elapsed),
    };
    let Some(date) = milliseconds.and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis) else { return label };
    format!("{label}   {}", date.format("%Y-%m-%d %H:%M:%S UTC"))
}

pub(crate) fn undo_history(app: &mut SoundApp, ui: &mut Ui) {
    ui.checkbox(&mut app.ui.undo_history_show_timestamps, crate::localization::text(TIMESTAMPS_LABEL));
    let show_timestamps = app.ui.undo_history_show_timestamps;
    let hist = app.engine.timed_undo_history();
    let n = hist.len();
    egui::ScrollArea::vertical().show(ui, |ui| {
        for (i, (name, created)) in hist.into_iter().enumerate() {
            let label = format!("{}  {}", i + 1, crate::localization::text(&name));
            if ui.selectable_label(i + 1 == n, history_label(label, created, show_timestamps)).clicked() {
                for _ in 0..(n - i - 1) {
                    let _ = app.run("edit.undo", json!({}));
                }
            }
        }
        if let Some((name, created)) = app.engine.timed_redo_entry() {
            let label = crate::localized_format!("(redo) {r}", r = crate::localization::text(name));
            ui.label(egui::RichText::new(history_label(label, created, show_timestamps)).italics().color(Tokens::current().text_dim));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::time::Duration;

    #[test]
    fn history_time_label_shows_known_utc_date() {
        let label = "1  New Artifact".to_string();
        let created = SystemTime::UNIX_EPOCH + Duration::from_secs(90_061);
        assert_eq!(history_label(label.clone(), created, false), label);
        assert_eq!(history_label(label, created, true), "1  New Artifact   1970-01-02 01:01:01 UTC");
    }

    #[test]
    fn showing_history_timestamps_changes_only_the_panel_preference() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("track.new", json!({"name": "Example"})).unwrap();
        let revision = app.engine.revision;
        let entries = app.engine.timed_undo_history();
        let (name, time) = &entries[0];
        let label = format!("1  {}", crate::localization::text(name));
        let with_timestamp = history_label(label.clone(), *time, true);
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(|ui, app| undo_history(app, ui), app);

        h.run_steps(2);
        h.get_by_label(&label);
        h.get_by_label(TIMESTAMPS_LABEL).click();
        h.run_steps(2);
        h.get_by_label(&with_timestamp);
        assert!(h.state().ui.undo_history_show_timestamps);
        assert_eq!(h.state().engine.revision, revision);
        assert_eq!(h.state().engine.timed_undo_history(), entries);
    }
}
