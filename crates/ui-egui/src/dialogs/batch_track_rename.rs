use egui::Ui;
use serde_json::{Value, json};
use soundcraft_engine::track_names::{TRACK_NAME_LIMIT, numbered};
use soundcraft_model::{Session, TrackId};

#[derive(Debug, Clone)]
pub struct BatchTrackRename {
    tracks: Vec<TrackId>,
    base: String,
    start: u64,
    digits: usize,
}

impl BatchTrackRename {
    pub(super) fn new(tracks: Vec<TrackId>) -> Self {
        Self { tracks, base: String::new(), start: 1, digits: 2 }
    }

    pub(super) fn show(&mut self, session: &Session, ui: &mut Ui, enter: bool) -> Option<Value> {
        let label = crate::localization::text;
        ui.horizontal(|ui| {
            let caption = ui.label(label("Base Name"));
            ui.add(egui::TextEdit::singleline(&mut self.base).hint_text(label("Keep each track name")).char_limit(TRACK_NAME_LIMIT))
                .labelled_by(caption.id);
        });
        ui.horizontal(|ui| {
            let start_label = ui.label(label("Starting Number"));
            ui.add(egui::DragValue::new(&mut self.start).range(0..=u32::MAX as u64)).labelled_by(start_label.id);
            let digits_label = ui.label(label("Number of Places"));
            ui.add(egui::DragValue::new(&mut self.digits).range(1..=20)).labelled_by(digits_label.id);
        });
        let ready = match numbered(session, &self.tracks, &self.base, self.start, self.digits) {
            Ok(rows) => {
                ui.label(label("Preview"));
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    egui::Grid::new("batch_track_names_preview").num_columns(2).striped(true).show(ui, |ui| {
                        ui.strong(label("Current Name"));
                        ui.strong(label("New Name"));
                        ui.end_row();
                        for row in &rows {
                            ui.label(&row.original);
                            ui.label(&row.name);
                            ui.end_row();
                        }
                    });
                });
                rows.iter().any(|row| row.original != row.name)
            }
            Err(error) => {
                ui.label(crate::localization::error_text(&error));
                false
            }
        };
        super::buttons_enabled(ui, "Rename", enter, ready)
            .then(|| json!({"tracks": self.tracks, "base": self.base, "start": self.start, "digits": self.digits}))
    }
}
