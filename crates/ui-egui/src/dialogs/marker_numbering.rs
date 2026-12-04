use egui::Ui;
use serde_json::{Value, json};
use soundcraft_engine::cmd::{MarkerRename, plan_marker_numbering};
use soundcraft_model::{MAX_NAME_CHARS, MarkerId, Session};

#[derive(Debug, Clone)]
pub struct NumberMarkers {
    ids: Vec<MarkerId>,
    prefix: String,
    start: u32,
    digits: usize,
}

impl NumberMarkers {
    pub(super) fn new(ids: Vec<MarkerId>) -> Self {
        Self { ids, prefix: String::new(), start: 1, digits: 2 }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, s: &Session, enter: bool) -> Option<Value> {
        let text = crate::localization::text;
        egui::Grid::new("number_markers").num_columns(2).show(ui, |ui| {
            let prefix = ui.label(text("Name Prefix"));
            ui.add(egui::TextEdit::singleline(&mut self.prefix).char_limit(MAX_NAME_CHARS)).labelled_by(prefix.id);
            ui.end_row();
            let start = ui.label(text("Starting Number"));
            ui.add(egui::DragValue::new(&mut self.start)).labelled_by(start.id);
            ui.end_row();
            let digits = ui.label(text("Minimum Digits"));
            ui.add(egui::DragValue::new(&mut self.digits).range(1..=10)).labelled_by(digits.id);
            ui.end_row();
        });
        ui.separator();
        let ready = match plan_marker_numbering(s, &self.ids, &self.prefix, self.start, self.digits) {
            Ok(labels) => {
                preview(ui, &labels);
                labels.iter().any(|label| label.original != label.name)
            }
            Err(error) => {
                ui.label(crate::localization::error_text(&error.to_string()));
                false
            }
        };
        super::buttons_enabled(ui, "Rename", enter, ready)
            .then(|| json!({"ids": self.ids, "prefix": self.prefix, "start_number": self.start, "digits": self.digits}))
    }
}

fn preview(ui: &mut Ui, labels: &[MarkerRename]) {
    ui.set_min_width(420.0);
    ui.columns(2, |columns| {
        columns[0].strong(crate::localization::text("Existing Name"));
        columns[1].strong(crate::localization::text("New Name"));
    });
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical().id_salt("marker_name_preview").max_height(132.0).show_rows(ui, height, labels.len(), |ui, rows| {
        for label in &labels[rows] {
            ui.columns(2, |columns| {
                columns[0].add(egui::Label::new(&label.original).truncate());
                columns[1].add(egui::Label::new(&label.name).truncate());
            });
        }
    });
}
