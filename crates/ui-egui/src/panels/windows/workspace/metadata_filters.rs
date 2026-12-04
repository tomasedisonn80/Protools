use crate::localization::text;
use soundcraft_engine::io::{WorkspaceMetadataCriterion, WorkspaceMetadataField as Field, WorkspaceMetadataOperator as Operator};

#[derive(Default)]
pub(super) struct MetadataFilters {
    open: bool,
    rules: Vec<WorkspaceMetadataCriterion>,
}

impl MetadataFilters {
    pub(super) fn active(&self) -> bool {
        self.rules.iter().any(|rule| !rule.value.trim().is_empty())
    }

    pub(super) fn criteria(&self) -> Vec<WorkspaceMetadataCriterion> {
        self.rules.iter().filter(|rule| !rule.value.trim().is_empty()).cloned().collect()
    }

    pub(super) fn toggle(&mut self, ui: &mut egui::Ui) {
        let label = text("Metadata Filters");
        if ui.toggle_value(&mut self.open, label).on_hover_text(text("Search authors and file comments stored in Broadcast Wave headers.")).clicked()
            && self.open
            && self.rules.is_empty()
        {
            self.rules.push(WorkspaceMetadataCriterion::default());
        }
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.open {
            return false;
        }
        let mut changed = false;
        let mut remove = None;
        for (index, rule) in self.rules.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let number = index + 1;
                    changed |= field(ui, &mut rule.field, number);
                    changed |= operator(ui, &mut rule.op, number);
                    let name = crate::localized_format!("Metadata value {number}", number = number);
                    changed |=
                        ui.add(egui::TextEdit::singleline(&mut rule.value).desired_width(95.0).char_limit(256)).accessible_name(&name).changed();
                    let name = crate::localized_format!("Remove metadata rule {number}", number = number);
                    if ui.small_button("×").accessible_name(&name).on_hover_text(&name).clicked() {
                        remove = Some(index);
                    }
                });
            });
        }
        if let Some(index) = remove {
            changed |= !self.rules.remove(index).value.trim().is_empty();
        }
        if ui.add_enabled(self.rules.len() < 8, egui::Button::new(text("Add Metadata Rule"))).clicked() {
            self.rules.push(WorkspaceMetadataCriterion::default());
        }
        changed
    }
}

fn field(ui: &mut egui::Ui, field: &mut Field, number: usize) -> bool {
    let label = |field| {
        text(match field {
            Field::Author => "Author",
            Field::Comment => "File comment",
        })
    };
    let before = *field;
    let name = crate::localized_format!("{field}, metadata field {number}", field = label(before), number = number);
    egui::ComboBox::from_id_salt("field")
        .selected_text(label(before))
        .show_ui(ui, |ui| {
            for item in [Field::Author, Field::Comment] {
                ui.selectable_value(field, item, label(item));
            }
        })
        .response
        .accessible_name(&name);
    before != *field
}

fn operator(ui: &mut egui::Ui, op: &mut Operator, number: usize) -> bool {
    use Operator::{Contains, DoesNotContain, EndsWith, Equals, StartsWith};
    let label = |op| {
        text(match op {
            Contains => "Contains",
            DoesNotContain => "Does not contain",
            StartsWith => "Starts with",
            EndsWith => "Ends with",
            Equals => "Equals",
        })
    };
    let before = *op;
    let name = crate::localized_format!("{operator}, metadata operator {number}", operator = label(before), number = number);
    egui::ComboBox::from_id_salt("operator")
        .selected_text(label(before))
        .show_ui(ui, |ui| {
            for item in [Contains, DoesNotContain, StartsWith, EndsWith, Equals] {
                ui.selectable_value(op, item, label(item));
            }
        })
        .response
        .accessible_name(&name);
    before != *op
}
