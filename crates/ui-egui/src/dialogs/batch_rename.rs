use egui::Ui;
use serde_json::{Value, json};
use soundcraft_model::ClipId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Prefix,
    Replace,
}

#[derive(Debug, Clone)]
pub struct BatchRename {
    clips: Vec<ClipId>,
    rule: Rule,
    prefix: String,
    find: String,
    replacement: String,
}

impl BatchRename {
    pub(super) fn new(clips: Vec<ClipId>) -> Self {
        Self { clips, rule: Rule::Prefix, prefix: String::new(), find: String::new(), replacement: String::new() }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, enter: bool) -> Option<Value> {
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.rule, Rule::Prefix, crate::localization::text("Add Prefix"));
            ui.radio_value(&mut self.rule, Rule::Replace, crate::localization::text("Replace Text"));
        });
        let ready = egui::Grid::new("batch_rename_rule")
            .num_columns(2)
            .show(ui, |ui| match self.rule {
                Rule::Prefix => {
                    text_field(ui, "Prefix", &mut self.prefix);
                    !self.prefix.trim().is_empty()
                }
                Rule::Replace => {
                    text_field(ui, "Find Text", &mut self.find);
                    text_field(ui, "Replacement Text", &mut self.replacement);
                    !self.find.is_empty()
                }
            })
            .inner;
        super::buttons_enabled(ui, "Rename", enter, ready).then(|| match self.rule {
            Rule::Prefix => json!({"clips": self.clips, "prefix": self.prefix}),
            Rule::Replace => json!({"clips": self.clips, "find": self.find, "replace": self.replacement}),
        })
    }
}

fn text_field(ui: &mut Ui, label: &'static str, value: &mut String) {
    let caption = ui.label(crate::localization::text(label));
    ui.text_edit_singleline(value).labelled_by(caption.id);
    ui.end_row();
}
