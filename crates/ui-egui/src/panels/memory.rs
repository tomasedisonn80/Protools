use super::{SoundApp, Ui, json, mono};
use soundcraft_model::SessionPosition;

/// One recallable memory-location row: number button, editable name, time, length, kind and delete.
fn memory_location_row(app: &mut SoundApp, ui: &mut Ui, n: u32, name: &str, loc: &str, len: &str, kind: &str) {
    let help = if kind == "none" { "Recall" } else { "Recall. Hold Shift to extend the edit selection." };
    if ui.button(n.to_string()).on_hover_text(crate::localization::text(help)).clicked() {
        let extend = kind != "none" && ui.input(|i| i.modifiers.shift);
        let _ = app.run("markers.recall", json!({"number": n, "extend": extend}));
    }
    let key = egui::Id::unique(("mem_name", n));
    let mut edit: String = ui.ctx().memory(|m| m.data.get_temp(key)).unwrap_or_else(|| name.to_string());
    let r = crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(&mut edit).desired_width(140.0)), crate::localization::text("Name"));
    if r.changed() {
        ui.ctx().memory_mut(|m| m.data.insert_temp(key, edit.clone()));
    }
    if r.lost_focus() && edit != name {
        let _ = app.run("markers.edit", json!({"number": n, "rename": edit}));
        ui.ctx().memory_mut(|m| m.data.remove::<String>(key));
    }
    ui.label(egui::RichText::new(loc).font(mono(11.0)));
    ui.label(egui::RichText::new(len).font(mono(11.0)));
    ui.label(crate::localization::text(kind));
    if crate::widgets::close_button(ui, "Delete marker").clicked() {
        let _ = app.run("markers.delete", json!({"number": n}));
    }
    ui.end_row();
}

pub(crate) fn memory_locations(app: &mut SoundApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.button(crate::localization::text("+ Marker")).clicked() {
            let _ = app.run("markers.add", json!({}));
        }
        if ui.button(crate::localization::text("+ Selection")).clicked() {
            let _ = app.run("markers.add", json!({"kind": "selection"}));
        }
    });
    let rows: Vec<(u32, String, String, String, String)> = {
        let s = app.engine.session();
        let f = |x: i64| s.format_timeline_position(x, s.edit.main_counter);
        s.markers
            .iter()
            .map(|m| {
                let kind = match m.kind {
                    soundcraft_model::MarkerKind::Marker => "marker",
                    soundcraft_model::MarkerKind::Selection => "selection",
                    soundcraft_model::MarkerKind::None => "none",
                };
                let len = if m.kind == soundcraft_model::MarkerKind::Selection { f(m.end - m.start) } else { String::new() };
                (m.number, m.name.clone(), f(m.start), len, kind.to_string())
            })
            .collect()
    };
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("mem_grid").striped(true).num_columns(6).show(ui, |ui| {
            for h in ["#", "Name", "Location", "Length", "Type", ""] {
                ui.label(egui::RichText::new(crate::localization::text(h)).strong());
            }
            ui.end_row();
            for (n, name, loc, len, kind) in &rows {
                memory_location_row(app, ui, *n, name, loc, len, kind);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton};
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_time::Range;

    #[test]
    fn shift_click_on_a_memory_number_extends_through_the_saved_range() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let track = app.run("track.new", json!({})).unwrap()["tracks"][0].clone();
        let marker = app.run("markers.add", json!({"kind": "selection", "start": 48_000, "end": 96_000})).unwrap();
        app.run("edit.select", json!({"tracks": [track], "start": 24_000})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(640.0, 400.0))
            .build_ui_state(|ui, app| memory_locations(app, ui), app);
        h.run_steps(2);
        let number = marker["number"].to_string();
        let pos = h.get_by_label(number.as_str()).rect().center();
        h.event(Event::ModifiersChanged(Modifiers::SHIFT));
        h.event(Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::SHIFT });
            h.step();
        }
        let edit = &h.state().engine.session().edit;
        assert_eq!(edit.selection, Range::new(24_000, 96_000));
        assert_eq!(edit.selected_tracks, [h.state().engine.session().tracks[0].id]);
    }
}
