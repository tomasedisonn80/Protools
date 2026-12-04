use super::{SoundApp, Ui, json};
use web_time::SystemTime;

const TIMESTAMPS_LABEL: &str = "Show Timestamps";
const CLEAR_LABEL: &str = "Clear History";
const CONFIRM_CLEAR_LABEL: &str = "Clear Undo and Redo";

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
    let confirm_id = ui.scope_id().with("clear_undo_history");
    let mut confirm = ui.ctx().data(|data| data.get_temp::<bool>(confirm_id)).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.checkbox(&mut app.ui.undo_history_show_timestamps, crate::localization::text(TIMESTAMPS_LABEL));
        let can_clear = app.engine.can_undo() || app.engine.can_redo();
        if ui.add_enabled(can_clear, egui::Button::new(crate::localization::text(CLEAR_LABEL))).clicked() {
            confirm = true;
        }
    });
    let show_timestamps = app.ui.undo_history_show_timestamps;
    let hist = app.engine.timed_undo_history();
    let redo = app.engine.timed_redo_history();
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
        for (i, (name, created)) in redo.into_iter().enumerate() {
            let label = crate::localized_format!("{step}  (redo) {edit}", step = n + i + 1, edit = crate::localization::text(&name));
            if ui.selectable_label(false, history_label(label, created, show_timestamps)).clicked() {
                let _ = app.run("edit.redo", json!({"steps": i + 1}));
            }
        }
    });
    if confirm {
        let modal = egui::Modal::new(confirm_id).show(ui.ctx(), |ui| {
            ui.heading(crate::localization::text("Clear Undo History?"));
            ui.label(crate::localization::text("Discard every undo and redo step for this session."));
            ui.horizontal(|ui| {
                if ui.button(crate::localization::text("Cancel")).clicked() {
                    ui.close();
                }
                if ui.button(crate::localization::text(CONFIRM_CLEAR_LABEL)).clicked() {
                    let _ = app.run("edit.clear_history", json!({}));
                    ui.close();
                }
            });
        });
        confirm = !modal.should_close();
    }
    ui.ctx().data_mut(|data| data.insert_temp(confirm_id, confirm));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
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

    #[test]
    fn clearing_history_requires_confirmation_and_preserves_the_current_document() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        for name in ["Saved track", "New track", "Undone track"] {
            app.run("track.new", json!({"name": name})).unwrap();
            if name == "Saved track" {
                app.engine.mark_clean();
            }
        }
        app.run("edit.undo", json!({})).unwrap();
        let before = app.engine.session_arc();
        let revision = app.engine.revision;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(|ui, app| undo_history(app, ui), app);
        h.run_steps(2);
        h.get_by_label(CLEAR_LABEL).click();
        h.run_steps(2);
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.state().engine.can_undo() && h.state().engine.can_redo());

        h.get_by_label(CLEAR_LABEL).click();
        h.run_steps(2);
        h.get_by_label(CONFIRM_CLEAR_LABEL).click();
        h.run_steps(2);
        let engine = &h.state().engine;
        assert!(std::sync::Arc::ptr_eq(&engine.session_arc(), &before));
        assert_eq!(engine.revision, revision);
        assert!(engine.is_dirty());
        assert!(!engine.can_undo() && !engine.can_redo());
    }

    #[test]
    fn choosing_a_later_redo_row_reapplies_edits_through_that_state() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        for name in ["First", "Second", "Third", "Fourth"] {
            app.run("track.new", json!({"name": name})).unwrap();
        }
        let original = app.engine.timed_undo_history();
        for _ in 0..3 {
            app.run("edit.undo", json!({})).unwrap();
        }
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(|ui, app| undo_history(app, ui), app);
        h.run_steps(2);
        h.get_by_label(&format!("3  (redo) {}", crate::localization::text(&original[2].0))).click();
        h.run_steps(2);
        let engine = &h.state().engine;
        let names: Vec<_> = engine.session().tracks.iter().map(|track| track.name.as_str()).collect();
        assert_eq!(names, ["First", "Second", "Third"]);
        assert_eq!(engine.timed_undo_history(), original[..3]);
        assert_eq!(engine.timed_redo_history(), original[3..]);
    }
}
