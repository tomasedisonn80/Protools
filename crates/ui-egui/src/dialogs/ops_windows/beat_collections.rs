use super::beat_preview::BeatPreview;
use crate::SoundApp;
use crate::localization::{Arg, error_text, format_positional, text};
use serde_json::json;
use soundcraft_engine::cmd::{BeatTriggerCollection, beat_trigger_collection_names};

const COMMAND: &str = "event.trigger_collection";

#[derive(Default, Clone, Debug)]
pub(super) struct CollectionForm {
    document: u64,
    name: String,
    status: String,
    open: bool,
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    let mut form = std::mem::take(&mut app.ops.beat_collections);
    if form.document != app.doc_epoch {
        form = CollectionForm { document: app.doc_epoch, ..Default::default() };
    }
    crate::widgets::checkbox(ui, &mut form.open, text("Trigger Collections"));
    if form.open {
        edit_form(app, ui, &mut form);
    }
    app.ops.beat_collections = form;
}

fn edit_form(app: &mut SoundApp, ui: &mut egui::Ui, form: &mut CollectionForm) {
    let name = text("Trigger collection name");
    let entry = ui.add(egui::TextEdit::singleline(&mut form.name).hint_text(name).char_limit(64).desired_width(180.0));
    crate::widgets::named_text_field(entry, name);
    ui.horizontal(|ui| {
        let preview = app.ops.beat_preview.as_ref().filter(|preview| preview.matches(app));
        let valid_name = !form.name.trim().is_empty();
        if ui.add_enabled(preview.is_some() && valid_name, egui::Button::new(text("Collect Approved Triggers"))).clicked()
            && let Some(preview) = preview
        {
            let collection = preview.collection();
            let result = app.run(
                COMMAND,
                json!({"action":"append", "name": form.name, "start": collection.range.start, "end": collection.range.end, "triggers": collection.triggers}),
            );
            form.status = result.map_or_else(
                |error| error_text(&error),
                |report| format_positional("Saved {} triggers · {} duplicates combined", &[Arg::new(&report["count"]), Arg::new(&report["duplicates"])]),
            );
        }
        if ui.add_enabled(valid_name, egui::Button::new(text("Load Trigger Collection"))).clicked() {
            let report = app.run(COMMAND, json!({"action":"load", "name": form.name}));
            match report.and_then(|value| serde_json::from_value::<BeatTriggerCollection>(value).map_err(|error| error.to_string())) {
                Ok(collection) => {
                    let n = collection.triggers.len();
                    app.ops.beat_result.clear();
                    app.ops.beat_map_status.clear();
                    app.ops.beat_preview = Some(BeatPreview::from_collection(app.doc_epoch, collection));
                    form.status = format_positional("Loaded {} saved triggers", &[Arg::new(&n)]);
                }
                Err(error) => form.status = error_text(&error),
            }
        }
    });
    egui::ComboBox::new("saved_beat_collections", text("Saved Trigger Collections"))
        .selected_text(if form.name.is_empty() { text("Choose Collection") } else { &form.name })
        .show_ui(ui, |ui| {
            for name in beat_trigger_collection_names(app.engine.session()) {
                ui.selectable_value(&mut form.name, name.to_owned(), name);
            }
        });
    if !form.status.is_empty() {
        ui.label(&form.status);
    }
}
