use super::{SoundApp, Ui, json, mono};
use soundcraft_model::{MarkerKind, SessionPosition};

#[derive(Clone, Default)]
struct MemoryFilter {
    text: String,
    kind: Option<MarkerKind>,
}

fn filter_kind_label(kind: Option<MarkerKind>) -> &'static str {
    match kind {
        None => "All Types",
        Some(MarkerKind::Marker) => "Marker",
        Some(MarkerKind::Selection) => "Selection",
        Some(MarkerKind::None) => "View Only",
    }
}

struct MemoryRow {
    number: u32,
    name: String,
    location: String,
    length: String,
    kind: MarkerKind,
    musical: bool,
    recall_tracks: Option<bool>,
}

fn memory_location_row(app: &mut SoundApp, ui: &mut Ui, row: MemoryRow) {
    let timed = row.kind != MarkerKind::None;
    let help = if row.recall_tracks.is_some() {
        "Recall. Hold Shift to extend the edit selection. Right-click for track recall."
    } else if timed {
        "Recall. Hold Shift to extend the edit selection."
    } else {
        "Recall"
    };
    let recall = ui.button(row.number.to_string()).on_hover_text(crate::localization::text(help));
    if recall.clicked() {
        let extend = timed && ui.input(|i| i.modifiers.shift);
        let _ = app.run("markers.recall", json!({"number": row.number, "extend": extend}));
    }
    if let Some(mut restore) = row.recall_tracks {
        recall.context_menu(|ui| {
            if ui.checkbox(&mut restore, crate::localization::text("Restore Saved Tracks")).changed() {
                let _ = app.run("markers.edit", json!({"number": row.number, "recall_tracks": restore}));
                ui.close();
            }
        });
    }
    let key = egui::Id::unique(("mem_name", row.number));
    let mut edit: String = ui.ctx().memory(|m| m.data.get_temp(key)).unwrap_or_else(|| row.name.clone());
    let r = crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(&mut edit).desired_width(140.0)), crate::localization::text("Name"));
    if r.changed() {
        ui.ctx().memory_mut(|m| m.data.insert_temp(key, edit.clone()));
    }
    if r.lost_focus() && edit != row.name {
        let _ = app.run("markers.edit", json!({"number": row.number, "rename": edit}));
        ui.ctx().memory_mut(|m| m.data.remove::<String>(key));
    }
    ui.label(egui::RichText::new(row.location).font(mono(11.0)));
    ui.label(egui::RichText::new(row.length).font(mono(11.0)));
    let kind = match row.kind {
        MarkerKind::Marker => "marker",
        MarkerKind::Selection => "selection",
        MarkerKind::None => "View Only",
    };
    ui.label(crate::localization::text(kind));
    if timed {
        let mut musical = row.musical;
        let reference = egui::ComboBox::from_id_salt(("memory_reference", row.number))
            .selected_text(crate::localization::text(if musical { "Musical" } else { "Absolute" }))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut musical, false, crate::localization::text("Absolute"));
                ui.selectable_value(&mut musical, true, crate::localization::text("Musical"));
            })
            .response;
        reference.ctx.accesskit_node_builder(reference.id, |node| {
            node.set_label(crate::localized_format!("Time reference for memory location {}", row.number));
        });
        if musical != row.musical {
            let reference = if musical { "musical" } else { "absolute" };
            let _ = app.run("markers.edit", json!({"number": row.number, "reference": reference}));
        }
    } else {
        ui.label("");
    }
    if crate::widgets::close_button(ui, "Delete marker").clicked() {
        let _ = app.run("markers.delete", json!({"number": row.number}));
    }
    ui.end_row();
}

pub(crate) fn memory_locations(app: &mut SoundApp, ui: &mut Ui) {
    let key = ui.scope_id().with("memory_location_filter");
    let mut filter = ui.ctx().data(|d| d.get_temp::<MemoryFilter>(key)).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        if ui.button(crate::localization::text("+ Marker")).clicked() {
            let _ = app.run("markers.add", json!({}));
        }
        if ui.button(crate::localization::text("+ Selection")).clicked() {
            let _ = app.run("markers.add", json!({"kind": "selection"}));
        }
        if ui.button(crate::localization::text("+ View")).on_hover_text(crate::localization::text("Save zoom and track heights")).clicked() {
            let _ = app.run("markers.add", json!({"kind": "none"}));
        }
        let find = crate::localization::text("Find memory locations");
        let response = ui.add(egui::TextEdit::singleline(&mut filter.text).hint_text(find).desired_width(135.0));
        crate::widgets::named_text_field(response, find).on_hover_text(crate::localization::text("Search names and comments"));
        let kind_filter = egui::ComboBox::from_id_salt("memory_location_kind")
            .selected_text(crate::localization::text(filter_kind_label(filter.kind)))
            .show_ui(ui, |ui| {
                for kind in [None, Some(MarkerKind::Marker), Some(MarkerKind::Selection), Some(MarkerKind::None)] {
                    ui.selectable_value(&mut filter.kind, kind, crate::localization::text(filter_kind_label(kind)));
                }
            })
            .response;
        kind_filter.ctx.accesskit_node_builder(kind_filter.id, |node| node.set_label(crate::localization::text("Memory location type")));
        if ui.add_enabled(!filter.text.is_empty() || filter.kind.is_some(), egui::Button::new(crate::localization::text("Clear Filter"))).clicked() {
            filter = MemoryFilter::default();
        }
    });
    let search = filter.text.trim().to_lowercase();
    let rows: Vec<MemoryRow> = {
        let s = app.engine.session();
        let f = |x: i64| s.format_timeline_position(x, s.edit.main_counter);
        s.markers
            .iter()
            .filter(|m| filter.kind.is_none_or(|kind| m.kind == kind))
            .filter(|m| search.is_empty() || m.name.to_lowercase().contains(&search) || m.comments.to_lowercase().contains(&search))
            .map(|m| {
                let length = if m.kind == MarkerKind::Selection { f(m.end - m.start) } else { String::new() };
                let location =
                    if m.kind == MarkerKind::None && soundcraft_engine::cmd::marker_has_zoom_layout(s, m.id) { String::new() } else { f(m.start) };
                MemoryRow {
                    number: m.number,
                    name: m.name.clone(),
                    location,
                    length,
                    kind: m.kind,
                    musical: soundcraft_engine::cmd::marker_is_musical(s, m.id),
                    recall_tracks: soundcraft_engine::cmd::marker_recall_tracks_enabled(s, m.id),
                }
            })
            .collect()
    };
    ui.ctx().data_mut(|d| d.insert_temp(key, filter));
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("mem_grid").striped(true).num_columns(7).show(ui, |ui| {
            for h in ["#", "Name", "Location", "Length", "Type", "Reference", ""] {
                ui.label(egui::RichText::new(crate::localization::text(h)).strong());
            }
            ui.end_row();
            for row in rows {
                memory_location_row(app, ui, row);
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
    fn selection_memory_restores_the_saved_track_when_enabled_after_reopening() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("track.new", json!({"count": 2})).unwrap();
        let first = app.engine.session().tracks[0].id;
        let second = app.engine.session().tracks[1].id;
        app.run("options.link_timeline_edit", json!({"value": true})).unwrap();
        app.run("edit.select", json!({"tracks": [first.0], "start": 24_000, "end": 48_000, "exact": true})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui_state(|ui, app| memory_locations(app, ui), app);
        h.run_steps(3);
        h.get_by_label("+ Selection").click();
        h.run_steps(2);
        let marker = &h.state().engine.session().markers[0];
        let number = marker.number;
        let label = number.to_string();
        let id = marker.id;
        assert_eq!(marker.track, None);
        assert_eq!(soundcraft_engine::cmd::marker_recall_tracks_enabled(h.state().engine.session(), id), Some(false));
        h.state_mut().run("edit.select", json!({"tracks": [second.0], "start": 72_000, "exact": true})).unwrap();
        h.get_by_label(label.as_str()).click();
        h.run_steps(2);
        assert_eq!(h.state().engine.session().edit.selected_tracks, [second]);

        h.get_by_label(label.as_str()).click_secondary();
        h.run_steps(2);
        h.get_by_label("Restore Saved Tracks").click();
        h.run_steps(2);
        assert_eq!(soundcraft_engine::cmd::marker_recall_tracks_enabled(h.state().engine.session(), id), Some(true));
        h.state_mut().run("edit.select", json!({"tracks": [second.0], "start": 72_000, "exact": true})).unwrap();
        let (bytes, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session_bytes(&mut engine, "Selection with tracks.scraftz", &bytes).unwrap();
        assert_eq!(engine.session().edit.selected_tracks, [second]);
        engine.execute("markers.recall", &json!({"number": number, "extend": true})).unwrap();
        assert_eq!(engine.session().edit.selected_tracks, [second], "Shift recall retains the current targets");
        assert_eq!(engine.session().edit.selection, Range::new(24_000, 72_000));

        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui_state(|ui, app| memory_locations(app, ui), app);
        h.run_steps(3);
        h.get_by_label(label.as_str()).click();
        h.run_steps(2);
        let s = h.state().engine.session();
        assert_eq!(s.edit.selection, Range::new(24_000, 48_000));
        assert_eq!(s.edit.timeline_selection, s.edit.selection);
        assert_eq!(s.edit.selected_tracks, [first]);
        assert_eq!(s.marker(id).unwrap().track, None);
    }

    #[test]
    fn a_reopened_view_only_location_recalls_zoom_and_heights_without_moving_either_range() {
        use soundcraft_model::TrackHeight;

        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("track.new", json!({"count": 2})).unwrap();
        let s = app.engine.session_mut();
        s.tracks[0].height = TrackHeight::Large;
        s.tracks[1].height = TrackHeight::Medium;
        let targets = [s.tracks[0].id, s.tracks[1].id];
        s.edit.zoom.samples_per_px = 96.0;
        s.edit.zoom.scroll = 32_000;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui_state(|ui, app| memory_locations(app, ui), app);
        h.run_steps(3);
        h.get_by_label("+ View").click();
        h.run_steps(2);
        let number = h.state().engine.session().markers[0].number.to_string();
        assert_eq!(h.state().engine.session().markers[0].kind, MarkerKind::None);

        let app = h.state_mut();
        app.run("track.new", json!({})).unwrap();
        let s = app.engine.session_mut();
        for track in &mut s.tracks {
            track.height = TrackHeight::Jumbo;
        }
        s.edit.link_timeline_edit = false;
        s.edit.zoom.samples_per_px = 512.0;
        s.edit.zoom.scroll = 4_000;
        s.edit.playhead = 23_000;
        app.run("edit.select", json!({"tracks": [targets[1]], "start": 12_000, "end": 17_000})).unwrap();
        app.run("edit.select_timeline", json!({"start": 50_000, "end": 54_000})).unwrap();
        let (bytes, _) = soundcraft_engine::io::session_bundle(app.engine.session()).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session_bytes(&mut reopened, "Layout.scraftz", &bytes).unwrap();
        reopened.transport_requests.clear();
        let before = reopened.session_arc();
        let transport = reopened.transport;
        let app = SoundApp::new(reopened, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui_state(|ui, app| memory_locations(app, ui), app);
        h.run_steps(3);
        h.get_by_label(number.as_str()).click();
        h.run_steps(2);
        let engine = &h.state().engine;
        let after = engine.session();
        assert_eq!(after.edit.zoom.samples_per_px, 96.0);
        assert_eq!(after.edit.zoom.scroll, 32_000);
        assert_eq!(after.tracks.iter().map(|t| t.height).collect::<Vec<_>>(), [TrackHeight::Large, TrackHeight::Medium, TrackHeight::Jumbo]);
        assert_eq!(after.edit.selection, before.edit.selection);
        assert_eq!(after.edit.timeline_selection, before.edit.timeline_selection);
        assert_eq!(after.edit.selected_tracks, before.edit.selected_tracks);
        assert_eq!(after.edit.playhead, before.edit.playhead);
        assert_eq!(engine.transport, transport);
        assert!(engine.transport_requests.is_empty());
        assert!(engine.undo_history().is_empty());
    }

    #[test]
    fn memory_location_filters_combine_comments_and_type_without_editing_the_session() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let mut numbers = Vec::new();
        for (name, kind, comments) in [
            ("Scene A", "marker", "Wind layer"),
            ("Scene B", "selection", "Low wind edit"),
            ("Scene C", "none", "Wind controls"),
            ("Scene D", "selection", "Spoken line"),
        ] {
            let result = app.run("markers.add", json!({"name": name, "kind": kind, "start": 1_000, "end": 2_000})).unwrap();
            let number = result["number"].clone();
            app.run("markers.edit", json!({"number": number, "comments": comments})).unwrap();
            if name == "Scene B" {
                app.run("markers.edit", json!({"number": number, "reference": "musical"})).unwrap();
            }
            numbers.push(number.to_string());
        }
        let before = app.engine.session_arc();
        let history = app.engine.undo_history().len();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui_state(|ui, app| memory_locations(app, ui), app);
        h.run_steps(3);
        let shown = |h: &Harness<SoundApp>| numbers.iter().map(|n| h.query_by_label(n.as_str()).is_some()).collect::<Vec<_>>();
        assert_eq!(shown(&h), [true, true, true, true]);
        for (number, value) in [(&numbers[0], "Absolute"), (&numbers[1], "Musical")] {
            let label = format!("Time reference for memory location {number}");
            assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::ComboBox, &label).value().as_deref(), Some(value));
        }
        let view_only_label = format!("Time reference for memory location {}", numbers[2]);
        assert!(h.query_by_role_and_label(egui::accesskit::Role::ComboBox, &view_only_label).is_none());

        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Find memory locations").focus();
        h.step();
        h.event(Event::Text("  wInD  ".into()));
        h.step();
        assert_eq!(shown(&h), [true, true, true, false]);

        let kind_filter = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Memory location type");
        assert_eq!(kind_filter.value().as_deref(), Some("All Types"));
        kind_filter.click();
        h.run_steps(2);
        h.get_by_label("Selection").click();
        h.run_steps(2);
        assert_eq!(shown(&h), [false, true, false, false]);

        h.get_by_label("Clear Filter").click();
        h.run_steps(2);
        assert_eq!(shown(&h), [true, true, true, true]);
        assert_eq!(h.state().engine.session(), before.as_ref());
        assert_eq!(h.state().engine.undo_history().len(), history);
    }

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
