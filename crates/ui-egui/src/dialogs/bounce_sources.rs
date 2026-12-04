use egui::Ui;
use soundcraft_engine::cmd::{BounceFileOutcome, BounceFileReport, MAX_BOUNCE_SOURCES, NamedBounceSource, usable_bounce_source_names};
use soundcraft_model::{BusId, Session};

pub(super) fn source_controls(ui: &mut Ui, session: &Session, source: &mut Option<BusId>, named: &mut Vec<NamedBounceSource>, packed: bool) -> bool {
    let valid = if named.is_empty() {
        super::bounce_source_form(ui, session, source, crate::localization::text("Source"))
    } else {
        ui.label(if packed {
            crate::localization::text("Sources become consecutive channel groups in this order.")
        } else {
            crate::localization::text("Each source adds its suffix to the file name.")
        });
        named_controls(ui, session, source, named, packed)
    };
    if ui.add_enabled(named.len() < MAX_BOUNCE_SOURCES, egui::Button::new(crate::localization::text("Add Bounce Source"))).clicked() {
        if named.is_empty() {
            push_source(named, session, *source);
        }
        let next = std::iter::once(None)
            .chain(session.busses.iter().map(|bus| Some(bus.id)))
            .find(|candidate| !named.iter().any(|item| &item.source == candidate))
            .unwrap_or(*source);
        push_source(named, session, next);
    }
    let names_valid = usable_bounce_source_names(named);
    if !names_valid {
        ui.label(if packed {
            crate::localization::text("Enter a distinct name for each stem.")
        } else {
            crate::localization::text("Enter a distinct name for each bounce file.")
        });
    }
    valid && names_valid
}

fn push_source(named: &mut Vec<NamedBounceSource>, session: &Session, source: Option<BusId>) {
    let label = source.and_then(|id| session.bus(id)).map_or_else(|| crate::localization::text("Main Mix"), |bus| bus.name.as_str());
    let name = if named.iter().any(|item| item.name == label) { format!("{label} {}", named.len() + 1) } else { label.to_owned() };
    named.push(NamedBounceSource { source, name });
}

fn named_controls(ui: &mut Ui, session: &Session, primary: &mut Option<BusId>, named: &mut Vec<NamedBounceSource>, packed: bool) -> bool {
    let mut valid = true;
    let mut remove = None;
    egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
        for (index, item) in named.iter_mut().enumerate() {
            let row = index + 1;
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    let label = crate::localized_format!("Bounce Source {row}", row = row);
                    valid &= super::bounce_source_form(ui, session, &mut item.source, &label);
                    let name = if packed {
                        crate::localized_format!("Stem label {row}", row = row)
                    } else {
                        crate::localized_format!("File suffix {row}", row = row)
                    };
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut item.name).hint_text(&name).desired_width(105.0).char_limit(soundcraft_model::MAX_NAME_CHARS),
                    );
                    crate::widgets::named_text_field(response, &name);
                    if ui.button(crate::localized_format!("Remove Source {row}", row = row)).clicked() {
                        remove = Some(index);
                    }
                })
            });
        }
    });
    if let Some(index) = remove {
        let removed = named.remove(index);
        if named.is_empty() {
            *primary = removed.source;
        }
    }
    valid
}

pub(super) fn show_results(ui: &mut Ui, files: &[BounceFileReport], enter: bool) -> bool {
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for file in files {
            let path = file.path.display();
            match &file.outcome {
                BounceFileOutcome::Written { .. } => ui.label(crate::localized_format!("Wrote {path}", path = path)),
                BounceFileOutcome::Failed(err) => {
                    ui.label(crate::localized_format!("Could not write {path}\n{error}", path = path, error = crate::localization::error_text(err)))
                }
                BounceFileOutcome::Cancelled => ui.label(crate::localized_format!("Cancelled {path}", path = path)),
            };
        }
    });
    super::buttons(ui, "OK", enter)
}
