use crate::localization::{error_text, text};
use soundcraft_engine::io::{CatalogTagQuery, parse_catalog_tags};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct TagPane {
    filter: Option<FilterFields>,
    editor: Option<(u64, String)>,
}

#[derive(Default)]
struct FilterFields {
    include: String,
    exclude: String,
}

impl TagPane {
    pub(super) fn toggle_filter(&mut self, ui: &mut egui::Ui) {
        let enabled = self.filter.is_some();
        let label = if enabled { "Clear Catalog Tag Filter" } else { "Filter Catalog by Tags" };
        if ui.button(text(label)).clicked() {
            self.filter = (!enabled).then(FilterFields::default);
            ui.close();
        }
    }

    pub(super) fn query(&mut self, ui: &mut egui::Ui) -> soundcraft_engine::Result<CatalogTagQuery> {
        let Some(filter) = &mut self.filter else {
            return CatalogTagQuery::parse("", "");
        };
        ui.horizontal_wrapped(|ui| {
            tag_field(ui, "Include Tags", &mut filter.include);
            tag_field(ui, "Exclude Tags", &mut filter.exclude);
        });
        let query = CatalogTagQuery::parse(&filter.include, &filter.exclude);
        if let Err(error) = &query {
            announce(ui, error_text(&error.to_string()));
        }
        query
    }

    pub(super) fn clear_editor(&mut self) {
        self.editor = None;
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, id: u64, current: &BTreeSet<String>) -> Option<Vec<String>> {
        if self.editor.as_ref().is_some_and(|(owner, _)| *owner != id) {
            self.editor = None;
        }
        let button = ui.button(text("Edit Catalog Tags…"));
        if button.clicked() {
            self.editor = Some((id, current.iter().map(String::as_str).collect::<Vec<_>>().join(", ")));
        }
        let (_, input) = self.editor.as_mut()?;
        let (field, parsed, save, cancel) = ui
            .horizontal_wrapped(|ui| {
                let field = tag_field(ui, "Catalog Tags", input);
                let parsed = parse_catalog_tags(input);
                let changed = parsed.as_ref().is_ok_and(|tags| tags != current);
                let save = ui.add_enabled(changed, egui::Button::new(text("Save Tags"))).clicked();
                let cancel = ui.button(text("Cancel Tag Edit")).clicked();
                (field, parsed, save, cancel)
            })
            .inner;
        if button.clicked() {
            field.request_focus();
        }
        if let Err(error) = &parsed {
            announce(ui, error_text(&error.to_string()));
        }
        if cancel {
            self.clear_editor();
            button.request_focus();
        }
        save.then(|| parsed.ok().map(|tags| tags.into_iter().collect())).flatten()
    }
}

fn tag_field(ui: &mut egui::Ui, label: &'static str, value: &mut String) -> egui::Response {
    let label = ui.label(text(label));
    ui.add(egui::TextEdit::singleline(value).desired_width(130.0).char_limit(2_112))
        .labelled_by(label.id)
        .on_hover_text(text("Separate tags with commas."))
}

fn announce(ui: &mut egui::Ui, label: String) {
    let response = ui.label(label);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
}
