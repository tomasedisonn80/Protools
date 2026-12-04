use super::drag::{pan_from_ruler, timeline_range};
use super::input::snap;
use super::layout::{COLUMN_TITLES_H, COLUMNS, Column, RULER_H, edit_columns, pixel_span, sample_at, track_header_width, x_of};
use super::tempo_editor;
use super::{
    Align2, Color32, Gesture, GridValue, NoteValue, Range, Rect, Samples, Sense, Session, Shape, SoundApp, Stroke, TimeFormat, Tokens, Tool, Ui,
    bold, format_position, json, pos2, regular, rgb, vec2,
};
use soundcraft_model::{BeatAnchors, BeatUnit, SessionPosition, TempoNotation, TimelineScale};

// ---- rulers ----------------------------------------------------------------------------------

fn ruler_label(id: &str) -> &'static str {
    match id {
        "bars_beats" => "Bars|Beats",
        "min_secs" => "Min:Secs",
        "timecode" => "Timecode",
        "feet_frames" => "Feet+Frames",
        "samples" => "Samples",
        "tempo" => "Tempo",
        "meter" => "Meter",
        "markers" => "Markers",
        "key" => "Key",
        "chords" => "Chords",
        "timecode2" => "Timecode 2",
        "markers2" => "Markers 2",
        "markers3" => "Markers 3",
        "markers4" => "Markers 4",
        "markers5" => "Markers 5",
        "tempo_editor" => "",
        _ => "",
    }
}

fn marker_ruler_menu(app: &mut SoundApp, ui: &mut Ui, rect: Rect, ruler: &str, name: Option<&str>, fallback: &str) {
    let lane = match ruler {
        "markers" => 1,
        "markers2" => 2,
        "markers3" => 3,
        "markers4" => 4,
        "markers5" => 5,
        _ => return,
    };
    let response = ui.interact(rect, ui.scope_id().with(("marker_ruler_name", ruler)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.unwrap_or(fallback)));
    let draft = response.id.with("name_draft");
    let open = egui::Popup::menu(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        if lane != 1 {
            marker_ruler_rename(app, ui, draft, ruler, name, fallback);
            ui.separator();
        }
        let edit = &app.engine.session().edit;
        let range = if edit.link_timeline_edit { edit.selection } else { edit.timeline_selection };
        if ui.add_enabled(!range.is_empty(), egui::Button::new(crate::localization::text("Copy Markers in Range"))).clicked() {
            let _ = app.run("edit.copy_ruler_markers", json!({"ruler": lane}));
            ui.close();
        }
        if ui
            .add_enabled(!app.engine.clipboard.markers.is_empty(), egui::Button::new(crate::localization::text("Paste Markers at Range Start")))
            .clicked()
        {
            let _ = app.run("edit.paste_merge_markers", json!({"ruler": lane}));
            ui.close();
        }
    });
    if open.is_none() {
        ui.ctx().data_mut(|d| d.remove::<String>(draft));
    }
    response.on_hover_text(crate::localization::text("Marker ruler actions"));
}

fn marker_ruler_rename(app: &mut SoundApp, ui: &mut Ui, draft: egui::Id, ruler: &str, name: Option<&str>, fallback: &str) {
    let saved = ui.ctx().data(|d| d.get_temp::<String>(draft));
    let opening = saved.is_none();
    let mut text = saved.unwrap_or_else(|| name.unwrap_or_default().to_string());
    let id = draft.with("field");
    let enter = ui.memory(|m| m.has_focus(id)) && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let field = ui.add(egui::TextEdit::singleline(&mut text).id(id).hint_text(fallback).char_limit(200).return_key(None));
    let field = crate::widgets::named_text_field(field, crate::localization::text("Marker ruler name"));
    if opening {
        field.request_focus();
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(&text)));
        state.store(ui.ctx(), id);
    }
    if (ui.button(crate::localization::text("Rename")).clicked() || enter)
        && app.run("view.rename_marker_ruler", json!({"ruler": ruler, "name": text})).is_ok()
    {
        ui.close();
    }
    if name.is_some() && ui.button(crate::localization::text("Use Default Name")).clicked() {
        let _ = app.run("view.rename_marker_ruler", json!({"ruler": ruler, "name": ""}));
        ui.close();
    }
    ui.ctx().data_mut(|d| d.insert_temp(draft, text));
}

// Use the same swatch for a marker head and its optional interval background.
fn marker_color(marker: &soundcraft_model::MemoryLocation) -> Color32 {
    marker.color.map_or(Color32::from_rgb(232, 200, 64), rgb)
}

fn paint_marker_intervals<'a>(
    painter: &egui::Painter,
    session: &Session,
    row: Rect,
    timeline: Rect,
    markers: impl Iterator<Item = &'a soundcraft_model::MemoryLocation>,
) {
    let mut boundaries: Vec<_> = markers.filter(|marker| marker.kind != soundcraft_model::MarkerKind::None).collect();
    boundaries.sort_unstable_by_key(|marker| (marker.start, marker.number));
    for (index, marker) in boundaries.iter().enumerate() {
        let left = x_of(session, timeline, marker.start).clamp(row.left(), row.right());
        let right = boundaries.get(index + 1).map_or(row.right(), |next| x_of(session, timeline, next.start)).clamp(row.left(), row.right());
        if left < right {
            let bounds = Rect::from_min_max(pos2(left, row.top()), pos2(right, row.bottom()));
            painter.rect_filled(bounds, 0.0, marker_color(marker).gamma_multiply(0.26));
        }
    }
}

pub fn ruler_height(id: &str) -> f32 {
    if id == "tempo_editor" { 70.0 } else { RULER_H }
}

/// A "nice" step in samples for ruler labels at the current zoom.
fn nice_step(spp: f64, sr: f64, min_px: f64) -> i64 {
    let min = spp * min_px;
    let steps_s = [0.001, 0.005, 0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0];
    for st in steps_s {
        if st * sr >= min {
            return (st * sr) as i64;
        }
    }
    (3600.0 * sr) as i64
}

/// Selection markers are blue, or red while any track is record-armed.
pub(super) fn selection_marker_colour(t: &Tokens, armed: bool) -> Color32 {
    if armed { t.rec } else { t.accent }
}

/// How far a half of the selection arrow reaches out from its cut edge, in px.
const ARROW_REACH: f32 = 10.0;

/// Corner points of one half of the selection arrow, tip first: the whole arrow points down at
/// `x`, a shaft on top and a head below with its tip at the foot of the ruler row, and is cut in
/// two along its vertical axis. `outward` picks the half: -1 for the left one (a start), +1 for the
/// right one (an end). Each half is a bar 4 px wide next to the cut and a wing 6 px further out from
/// mid-height, whose slope runs back to the tip. Mirroring `outward` is the only difference between
/// the halves, so they always fit together.
pub(super) fn arrow_half(x: f32, row: Rect, outward: f32) -> [egui::Pos2; 5] {
    let (top, bottom) = (row.min.y + 0.5, row.max.y - 0.5);
    let (mid, bar, wing) = ((top + bottom) / 2.0, x + outward * 4.0, x + outward * ARROW_REACH);
    [pos2(x, bottom), pos2(wing, mid), pos2(bar, mid), pos2(bar, top), pos2(x, top)]
}

/// The markers for a selection from `x0` to `x1`: the left half of the arrow at the start, the right
/// half at the end, each filled and outlined. An empty selection (`x0 == x1`) joins them into the
/// whole arrow on the insertion point, filled and outlined as one so no seam shows.
pub(super) fn selection_markers(x0: f32, x1: f32, row: Rect, fill: Color32, outline: Color32) -> Vec<Shape> {
    let (left, right) = (arrow_half(x0, row, -1.0), arrow_half(x1, row, 1.0));
    let stroke = Stroke::new(1.0, outline);
    // Each half is concave, so it is filled as the bar down to mid-height plus the wing's triangle.
    if x0 == x1 {
        vec![
            Shape::convex_polygon(vec![left[3], right[3], right[2], left[2]], fill, Stroke::NONE),
            Shape::convex_polygon(vec![left[1], right[1], left[0]], fill, Stroke::NONE),
            Shape::closed_line(vec![right[0], right[1], right[2], right[3], left[3], left[2], left[1]], stroke),
        ]
    } else {
        let mut shapes = Vec::new();
        for half in [left, right] {
            let [tip, wing, mid, top, cut] = half;
            let seam = pos2(cut.x, mid.y);
            shapes.push(Shape::convex_polygon(vec![cut, top, mid, seam], fill, Stroke::NONE));
            shapes.push(Shape::convex_polygon(vec![wing, seam, tip], fill, Stroke::NONE));
            shapes.push(Shape::closed_line(half.to_vec(), stroke));
        }
        shapes
    }
}

/// Draw each enabled ruler and handle its clicks and double-clicks against the visible sample range.
fn draw_marker_ruler(app: &mut SoundApp, ui: &mut Ui, painter: &egui::Painter, s: &Session, place: &RulerRow, id: &str) {
    let (row, tl) = (place.row, place.tl);
    let t = Tokens::current();
    let lane: u8 = match id {
        "markers2" | "chords" => 2,
        "markers3" => 3,
        "markers4" => 4,
        "markers5" => 5,
        _ => 1,
    };
    painter.rect_filled(row, 0.0, if id == "chords" { Color32::from_rgb(40, 56, 60) } else { t.marker_ruler });
    let shown = |m: &&soundcraft_model::MemoryLocation| {
        m.track.is_none()
            && (m.ruler == lane || (lane == 1 && m.ruler == 0))
            && (m.kind != soundcraft_model::MarkerKind::None || !soundcraft_engine::cmd::marker_has_zoom_layout(s, m.id))
    };
    if id != "chords" && s.edit.flag("view.marker.ruler_lane_color") {
        paint_marker_intervals(painter, s, row, tl, s.markers.iter().filter(shown));
    }
    for m in s.markers.iter().filter(shown) {
        let x = x_of(s, tl, m.start);
        let col = marker_color(m);
        if m.kind == soundcraft_model::MarkerKind::Selection {
            let x1 = x_of(s, tl, m.end);
            painter.rect_filled(Rect::from_min_max(pos2(x, row.min.y + 3.0), pos2(x1, row.max.y - 3.0)), 2.0, col.gamma_multiply(0.5));
        }
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x - 5.0, row.min.y + 2.0),
                pos2(x + 5.0, row.min.y + 2.0),
                pos2(x + 5.0, row.max.y - 6.0),
                pos2(x, row.max.y - 2.0),
                pos2(x - 5.0, row.max.y - 6.0),
            ],
            col,
            Stroke::NONE,
        ));
        painter.text(pos2(x + 8.0, row.center().y), Align2::LEFT_CENTER, &m.name, bold(11.0), t.marker_text);
    }
    // Click on the marker ruler: recall a marker; double-click renames it, or adds one.
    let resp = ui.interact(row, ui.scope_id().with(("marker_ruler", lane)), Sense::click());
    if id != "chords" {
        resp.context_menu(|ui| marker_numbering_row(app, ui, s, lane));
    }
    if let Some(p) = resp.interact_pointer_pos() {
        let hit = s.markers.iter().filter(shown).find(|m| (x_of(s, tl, m.start) - p.x).abs() < 8.0);
        let modifiers = ui.input(|i| i.modifiers);
        if resp.double_clicked() && !modifiers.shift {
            match hit {
                Some(m) => app.dialogs.open_rename_marker(m.id, &m.name),
                None => {
                    let _ = app.run("markers.add", json!({"at": sample_at(s, tl, p.x).max(0), "ruler": lane}));
                }
            }
        } else if resp.clicked()
            && let Some(m) = hit
        {
            if modifiers.alt {
                let _ = app.run("markers.delete", json!({"number": m.number}));
            } else {
                let _ = app.run("markers.recall", json!({"number": m.number, "extend": modifiers.shift}));
            }
        }
    }
}

fn marker_numbering_row(app: &mut SoundApp, ui: &mut Ui, s: &Session, lane: u8) {
    let range = if s.edit.link_timeline_edit { s.edit.selection } else { s.edit.timeline_selection };
    let mut markers = soundcraft_engine::cmd::ruler_markers_in_range(s, lane, range);
    let first = markers.next();
    let second = markers.next();
    if ui.add_enabled(second.is_some(), egui::Button::new(crate::localization::text("Batch Rename Markers…"))).clicked() {
        let ids = first.into_iter().chain(second).chain(markers).map(|marker| marker.id).collect();
        app.dialogs.open_marker_numbering(ids);
        ui.close();
    }
}

pub(super) fn draw_rulers(app: &mut SoundApp, ui: &mut Ui, area: Rect, tl: Rect, rulers: &[String]) {
    let t = Tokens::current();
    let s = app.engine.session_arc();
    ui.painter().rect_filled(area, 0.0, t.ruler_bg);
    let view = Range::new(sample_at(&s, tl, tl.min.x), sample_at(&s, tl, tl.max.x));
    let sr = s.sample_rate;
    let head_w = track_header_width(&s);
    let main =
        rulers
            .iter()
            .position(|id| TimeFormat::from_id(id) == Some(s.edit.main_counter))
            .or_else(|| {
                if s.edit.link_timeline_edit { None } else { rulers.iter().position(|id| TimeFormat::from_id(id).is_some() || id == "timecode2") }
            })
            .unwrap_or(0);
    let marker = selection_marker_colour(&t, s.tracks.iter().any(|track| track.mixer.record_arm));
    let mut y0 = area.min.y + 3.0;
    for (i, id) in rulers.iter().enumerate() {
        let h = ruler_height(id);
        let row = Rect::from_min_max(pos2(tl.min.x, y0), pos2(tl.max.x, y0 + h));
        let place = RulerRow { tl, row, view, bottom: i + 1 == rulers.len() };
        let lab = Rect::from_min_max(pos2(area.min.x, y0), pos2(area.min.x + head_w, y0 + h));
        y0 += h;
        let painter = ui.painter().with_clip_rect(row);
        let fallback = crate::localization::text(ruler_label(id));
        let name = soundcraft_engine::cmd::marker_ruler_name(&s, id);
        ui.painter().with_clip_rect(lab).text(
            pos2(lab.max.x - 12.0, lab.center().y),
            Align2::RIGHT_CENTER,
            name.as_deref().unwrap_or(fallback),
            bold(11.0),
            t.ruler_text,
        );
        if matches!(id.as_str(), "markers" | "markers2" | "markers3" | "markers4" | "markers5") {
            marker_ruler_menu(app, ui, lab.with_min_x(lab.min.x + 58.0), id, name.as_deref(), fallback);
        }
        let fmt = TimeFormat::from_id(id);
        if fmt.is_some() || id == "timecode2" {
            let pan = crate::localization::text("Middle-drag the ruler to pan the timeline");
            let tip = if s.edit.link_timeline_edit && s.edit.tool != Tool::Zoom && !app.edit_layout.zoom_once {
                let select = crate::localization::text("Double-click the ruler to select all visible track material");
                format!("{pan}\n{select}")
            } else {
                pan.to_string()
            };
            ui.interact(lab, ui.scope_id().with(("timebase_label", id)), Sense::hover()).on_hover_text(tip);
        }
        match id.as_str() {
            "tempo" => {
                painter.rect_filled(row.shrink2(vec2(0.0, 1.0)), 0.0, t.tempo_ruler);
                let tresp = ui.interact(row, ui.scope_id().with("tempo_ruler"), Sense::click());
                if tresp.double_clicked()
                    && let Some(p) = tresp.interact_pointer_pos()
                {
                    let at = s
                        .tempo
                        .tempos()
                        .iter()
                        .map(|event| s.tempo.tick_to_samples(event.tick, sr))
                        .find(|at| {
                            let offset = p.x - x_of(&s, tl, *at);
                            (-2.0..=8.0).contains(&offset)
                        })
                        .unwrap_or_else(|| snap(&s, sample_at(&s, tl, p.x).max(0)));
                    app.dialogs.open_tempo_change(&s, at);
                }
                let mut label_end = f32::MIN;
                for ev in s.tempo.tempos() {
                    let x = x_of(&s, tl, s.tempo.tick_to_samples(ev.tick, sr));
                    painter.add(Shape::convex_polygon(
                        vec![pos2(x, row.min.y + 3.0), pos2(x + 7.0, row.center().y), pos2(x, row.max.y - 3.0)],
                        Color32::from_rgb(220, 60, 50),
                        Stroke::NONE,
                    ));
                    if x > label_end {
                        let unit = s.tempo_unit(ev.tick);
                        let authored = (ev.bpm / unit.quarter_ratio() * 100.0).round() / 100.0;
                        let label = if unit == BeatUnit::QUARTER {
                            authored.to_string()
                        } else {
                            let note = crate::dialogs::beat_unit_label(unit);
                            crate::localized_format!("{note} = {bpm}", note = note, bpm = authored)
                        };
                        let bounds =
                            painter.text(pos2(x + 10.0, row.center().y), Align2::LEFT_CENTER, label, bold(11.0), Color32::from_rgb(230, 240, 230));
                        label_end = (bounds.max.x + 6.0).max(x + 46.0);
                    }
                }
            }
            "meter" => {
                painter.rect_filled(row.shrink2(vec2(0.0, 1.0)), 0.0, t.meter_ruler);
                let response = ui.interact(row, ui.scope_id().with("meter_ruler"), Sense::click());
                if response.double_clicked()
                    && let Some(point) = response.interact_pointer_pos()
                {
                    let at = s
                        .tempo
                        .meters()
                        .iter()
                        .map(|event| s.tempo.tick_to_samples(event.tick, sr))
                        .find(|at| {
                            let offset = point.x - x_of(&s, tl, *at);
                            (-2.0..=30.0).contains(&offset)
                        })
                        .unwrap_or_else(|| snap(&s, sample_at(&s, tl, point.x).max(0)));
                    app.dialogs.open_meter_change(&s, at);
                }
                let meters = s.tempo.meters();
                for (i, ev) in meters.iter().enumerate() {
                    let partial = i
                        .checked_sub(1)
                        .and_then(|prev| meters.get(prev))
                        .is_some_and(|prev| (ev.tick - prev.tick).rem_euclid(prev.ticks_per_bar()) != 0);
                    let x = x_of(&s, tl, s.tempo.tick_to_samples(ev.tick, sr));
                    painter.text(
                        pos2(x + 6.0, row.center().y),
                        Align2::LEFT_CENTER,
                        if partial { format!("{}/{} *", ev.numerator, ev.denominator) } else { format!("{}/{}", ev.numerator, ev.denominator) },
                        bold(11.0),
                        Color32::from_rgb(230, 236, 240),
                    );
                    if partial && row.x_range().contains(x) {
                        let meter_hit = Rect::from_min_size(pos2(x + 4.0, row.min.y), vec2(46.0, row.height())).intersect(row);
                        let resp = ui.interact(meter_hit, ui.scope_id().with(("partial_meter", ev.tick)), Sense::hover());
                        let name =
                            crate::localized_format!("{meter} follows a partial measure", meter = format!("{}/{}", ev.numerator, ev.denominator));
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
                        resp.on_hover_text(name);
                    }
                }
            }
            "tempo_editor" => {
                tempo_editor::show(app, ui, &painter, &s, tl, row, lab);
            }
            "key" => {
                painter.rect_filled(row, 0.0, Color32::from_rgb(64, 52, 88));
                if s.key_signatures.is_empty() {
                    painter.text(
                        pos2(tl.min.x + 6.0, row.center().y),
                        Align2::LEFT_CENTER,
                        crate::localization::text("C major"),
                        bold(11.0),
                        Color32::from_rgb(220, 214, 236),
                    );
                }
                for (at, k) in &s.key_signatures {
                    let x = x_of(&s, tl, *at);
                    painter.line_segment([pos2(x, row.min.y + 2.0), pos2(x, row.max.y - 2.0)], Stroke::new(2.0, Color32::from_rgb(200, 180, 240)));
                    painter.text(pos2(x + 5.0, row.center().y), Align2::LEFT_CENTER, k, bold(11.0), Color32::from_rgb(236, 230, 250));
                }
                let resp = ui.interact(row, ui.scope_id().with("key_ruler"), Sense::click());
                if resp.double_clicked()
                    && let Some(p) = resp.interact_pointer_pos()
                {
                    let at = snap(&s, sample_at(&s, tl, p.x).max(0));
                    app.dialogs.open_key_change(&s, at);
                }
            }
            "timecode2" => {
                // A second timecode ruler at 25 fps when the session runs at another rate (or 30 otherwise).
                let alt = if s.frame_rate == soundcraft_time::FrameRate::Fps25 {
                    soundcraft_time::FrameRate::Fps30
                } else {
                    soundcraft_time::FrameRate::Fps25
                };
                timebase_ruler(&painter, &s, &place, TimeFormat::Timecode, alt);
                timebase_input(app, ui, &painter, &s, &place, id, i == main);
            }
            "markers" | "markers2" | "markers3" | "markers4" | "markers5" | "chords" => {
                draw_marker_ruler(app, ui, &painter, &s, &place, id);
            }
            _ => {
                if let Some(f) = fmt {
                    timebase_ruler(&painter, &s, &place, f, s.timebase_rate(f));
                    timebase_input(app, ui, &painter, &s, &place, id, i == main);
                }
            }
        }
        if i == main {
            draw_ruler_selection(ui, &painter, &s, &place, app.gesture.as_ref(), marker);
        }
        if id == "min_secs" || id == "bars_beats" || id == "timecode" || id == "samples" || id == "feet_frames" {
            // Main timebase marker (blue tick like a selected ruler).
            if Some(s.edit.main_counter) == fmt {
                ui.painter().rect_filled(Rect::from_min_size(pos2(lab.min.x + 6.0, lab.center().y - 3.0), vec2(6.0, 6.0)), 1.0, t.accent);
            }
        }
    }
    ui.painter().line_segment([pos2(area.min.x, area.max.y - 1.0), pos2(area.max.x, area.max.y - 1.0)], Stroke::new(1.0, t.border));
}

fn draw_ruler_selection(ui: &Ui, painter: &egui::Painter, s: &Session, place: &RulerRow, gesture: Option<&Gesture>, marker: Color32) {
    let RulerRow { tl, row, .. } = *place;
    let sel = if s.edit.link_timeline_edit {
        s.edit.selection
    } else if let Some(Gesture::TimelineRange { preview, .. }) = gesture {
        *preview
    } else {
        s.edit.timeline_selection
    };
    let (x0, x1) = (x_of(s, tl, sel.start), x_of(s, tl, sel.end));
    if !s.edit.link_timeline_edit && !sel.is_empty() {
        painter.rect_filled(Rect::from_min_max(pos2(x0, row.min.y), pos2(x1, row.max.y)), 0.0, marker.gamma_multiply(0.24));
    }
    // The start's left half reaches out to the left of the timeline when the start is at its
    // edge (a new session: insertion at 0, scroll 0), so the clip widens by that much, over
    // the empty strip next to the ruler row only (never into the track headers below). A start
    // scrolled out of view keeps the plain clip, so its half does not show in that strip.
    let reach = if x0 >= tl.min.x { ARROW_REACH } else { 0.0 };
    let markers = ui.painter().with_clip_rect(row.with_min_x(row.min.x - reach));
    markers.extend(selection_markers(x0, x1, row, marker, Tokens::current().text_dark));
}

/// Ruler input handles panning, zoom, timeline range gestures and transport location.
fn timebase_input(app: &mut SoundApp, ui: &mut Ui, painter: &egui::Painter, s: &Session, place: &RulerRow, id: &str, main: bool) {
    let RulerRow { tl, row, .. } = *place;
    let resp = ui.interact(row, ui.scope_id().with(("ruler", id)), Sense::click_and_drag());
    if TimeFormat::from_id(id) == Some(TimeFormat::BarsBeats) && !app.edit_layout.zoom_once {
        beat_anchor_ruler(app, ui, painter, s, tl, row, &resp);
    }
    let middle = egui::PointerButton::Middle;
    if resp.dragged_by(middle) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if resp.drag_started_by(middle)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let initial_scroll = s.edit.zoom.scroll;
            app.gesture = Some(Gesture::RulerPan { origin_x: origin.x, initial_scroll });
            pan_from_ruler(app, initial_scroll, p.x - origin.x);
        }
        return;
    }
    if app.edit_layout.zoom_once || s.edit.tool == Tool::Zoom {
        super::input::zoom_pointer(app, ui, &resp, row, tl);
        return;
    }
    if s.edit.link_timeline_edit && resp.double_clicked_by(egui::PointerButton::Primary) {
        let _ = app.run("edit.select_visible_material", json!({}));
        return;
    }
    if id == "timecode2" && s.edit.link_timeline_edit {
        return;
    }
    let Some(p) = resp.interact_pointer_pos() else { return };
    let primary = egui::PointerButton::Primary;
    if !s.edit.link_timeline_edit && !app.is_playing() && !app.engine.transport.recording {
        let selection = s.edit.timeline_selection;
        let at = sample_at(s, tl, p.x).clamp(0, soundcraft_time::MAX_POSITION);
        if main && selection.start < at && at < selection.end && resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.drag_started_by(primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let anchor = sample_at(s, tl, origin.x).clamp(0, soundcraft_time::MAX_POSITION);
            let original = (main && selection.start < anchor && anchor < selection.end).then_some(selection);
            app.gesture = Some(Gesture::TimelineRange { anchor, original, preview: timeline_range(original, anchor, at) });
        }
        if resp.dragged_by(primary) {
            return;
        }
    }
    if resp.clicked() || resp.dragged_by(primary) {
        let at = sample_at(s, tl, p.x).max(0);
        let _ = app.run("transport.locate", json!({"at": at}));
    }
}

fn beat_anchor_ruler(app: &mut SoundApp, ui: &mut Ui, painter: &egui::Painter, s: &Session, tl: Rect, row: Rect, response: &egui::Response) {
    let anchors = s.beat_anchors();
    let theme = Tokens::current();
    for (index, anchor) in anchors.iter().enumerate() {
        let x = x_of(s, tl, anchor.sample);
        if !row.x_range().contains(x) {
            continue;
        }
        let y = row.top() + 4.0;
        let hit = Rect::from_center_size(pos2(x, y), vec2(18.0, 16.0)).intersect(row);
        let marker = ui.interact(hit, response.id.with(anchor.tick), if anchor.tick == 0 { Sense::click() } else { Sense::click_and_drag() });
        let label = crate::localized_format!(
            "Beat anchor {beat} at sample {sample}",
            beat = s.format_timeline_position(anchor.sample, TimeFormat::BarsBeats),
            sample = anchor.sample
        );
        marker.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        let marker = marker.on_hover_text(label);
        if marker.hovered() && anchor.tick != 0 {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let dragging = marker.dragged_by(egui::PointerButton::Primary);
        let released = marker.drag_stopped_by(egui::PointerButton::Primary);
        paint_beat_anchor(painter, x, y, if dragging { theme.accent.gamma_multiply(0.45) } else { theme.accent });
        if marker.has_focus() {
            painter.rect_stroke(hit, 1.0, Stroke::new(1.0, theme.accent), egui::StrokeKind::Inside);
        }

        let drag_id = marker.id.with("pointer_offset");
        if marker.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        {
            marker.request_focus();
            ui.ctx().data_mut(|data| data.insert_temp(drag_id, origin.x - x));
        }
        if dragging && crate::framework::escape_pressed(ui.ctx()) {
            ui.ctx().data_mut(|data| data.remove::<f32>(drag_id));
        }
        if (dragging || released)
            && let Some(offset) = ui.ctx().data(|data| data.get_temp::<f32>(drag_id))
            && let Some(pointer) = marker.interact_pointer_pos()
        {
            let target_x = pointer.x - offset;
            let at = if (target_x - x).abs() < 0.25 {
                anchor.sample
            } else {
                snap(s, sample_at(s, tl, target_x).clamp(0, soundcraft_engine::cmd::MAX_POSITION))
            };
            let lower = index.checked_sub(1).and_then(|i| anchors.get(i)).map_or(0, |a| a.sample);
            let upper = anchors.get(index + 1).map_or(soundcraft_engine::cmd::MAX_POSITION + 1, |a| a.sample);
            let colour = if (lower + 1..upper).contains(&at) { theme.accent } else { theme.rec };
            let preview = x_of(s, tl, at);
            painter.line_segment([pos2(x, y), pos2(preview, y)], Stroke::new(1.0, colour));
            paint_beat_anchor(painter, preview, y, colour);
            if released && at != anchor.sample {
                let _ = app.run("event.beat_anchor_move", json!({"tick": anchor.tick, "at": at}));
            }
        }
        if released {
            ui.ctx().data_mut(|data| data.remove::<f32>(drag_id));
        }
        let keyboard_edit = marker.has_focus() && !dragging && app.dialogs.open.is_none();
        if keyboard_edit {
            let history = ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z) {
                    Some("edit.redo")
                } else if input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z) {
                    Some("edit.undo")
                } else {
                    None
                }
            });
            if let Some(command) = history {
                let _ = app.run(command, json!({}));
            }
        }
        let edit = marker.double_clicked() || (keyboard_edit && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)));
        if anchor.tick != 0 && edit {
            app.dialogs.set(crate::dialogs::Dialog::MoveBeatAnchor { at: anchor.sample, tick: anchor.tick });
        } else if marker.clicked() {
            let _ = app.run("transport.locate", json!({"at": anchor.sample}));
        }
        marker.context_menu(|ui| beat_anchor_menu(app, ui, s, anchor.sample, Some(anchor.tick)));
    }

    let context = response.id.with("beat_anchor_target");
    if response.secondary_clicked()
        && let Some(point) = response.interact_pointer_pos()
    {
        let at = sample_at(s, tl, point.x).max(0);
        ui.ctx().data_mut(|data| data.insert_temp(context, at));
    }
    response.context_menu(|ui| {
        let at = ui.ctx().data(|data| data.get_temp::<Samples>(context)).unwrap_or(s.edit.selection.start);
        beat_anchor_menu(app, ui, s, at, None);
    });
}

fn paint_beat_anchor(painter: &egui::Painter, x: f32, y: f32, colour: Color32) {
    let points = vec![pos2(x, y - 3.0), pos2(x + 3.0, y), pos2(x, y + 3.0), pos2(x - 3.0, y)];
    painter.add(Shape::convex_polygon(points, colour, Stroke::NONE));
}

fn beat_anchor_menu(app: &mut SoundApp, ui: &mut Ui, s: &Session, at: Samples, hit: Option<i64>) {
    if let Some(tick) = hit {
        if tick != 0 && ui.button(crate::localization::text("Move Beat Anchor…")).clicked() {
            app.dialogs.set(crate::dialogs::Dialog::MoveBeatAnchor { at, tick });
            ui.close();
        }
        if ui.button(crate::localization::text("Remove Beat Anchor")).clicked() {
            let _ = app.run("event.beat_anchor_remove", json!({"tick": tick}));
            ui.close();
        }
    } else if ui.button(crate::localization::text("Anchor Beat Here…")).clicked() {
        app.dialogs.open_beat_anchor(s, at);
        ui.close();
    }
}

/// Where a timebase ruler sits: the timeline, its row and the visible range, and whether it is the bottom ruler.
#[derive(Clone, Copy)]
struct RulerRow {
    tl: Rect,
    row: Rect,
    view: Range,
    bottom: bool,
}

fn timebase_ruler(painter: &egui::Painter, s: &Session, place: &RulerRow, f: TimeFormat, rate: soundcraft_time::FrameRate) {
    let RulerRow { tl, row, view, bottom } = *place;
    let t = Tokens::current();
    let sr = s.sample_rate;
    let spp = if TimelineScale::for_session(s) == TimelineScale::Musical {
        (view.len() as f64 / f64::from(row.width().max(1.0))).max(0.01)
    } else {
        s.edit.zoom.samples_per_px
    };
    let mut marks: Vec<(Samples, bool)> = Vec::new();
    match f {
        TimeFormat::BarsBeats => {
            // Bars every n so labels are ≥ 60 px apart.
            let bar_px = {
                let b = GridValue::Note { value: NoteValue::Bar, dotted: false, triplet: false };
                let start = view.start.max(0);
                let step = b.step_samples(start, sr, &s.tempo, rate);
                pixel_span(s, start, start.saturating_add(step))
            };
            let every = [1i64, 2, 4, 8, 16, 32, 64, 128].into_iter().find(|n| bar_px * *n as f64 >= 60.0).unwrap_or(256);
            let first = s.tempo.bar_beat_at(view.start.max(0), sr).bar;
            let mut bar = first - (first - 1).rem_euclid(every);
            let mut guard = 0;
            loop {
                let at = s.tempo.samples_at_bar_beat(soundcraft_time::BarBeat { bar, beat: 1, tick: 0 }, sr);
                if at > view.end || guard > 400 {
                    break;
                }
                marks.push((at, true));
                if bar_px * every as f64 >= 240.0 {
                    let m = s.tempo.meter_at_tick(s.tempo.samples_to_ticks(at, sr));
                    for beat in 2..=i64::from(m.numerator) {
                        marks.push((s.tempo.samples_at_bar_beat(soundcraft_time::BarBeat { bar, beat, tick: 0 }, sr), false));
                    }
                }
                bar += every;
                guard += 1;
            }
        }
        TimeFormat::Samples => {
            let step = {
                let min = spp * 90.0;
                let mut st = 1i64;
                while (st as f64) < min {
                    st *= if st.to_string().starts_with('1') {
                        2
                    } else if st.to_string().starts_with('2') {
                        5
                    } else {
                        2
                    };
                    if st > 10_000_000_000 {
                        break;
                    }
                }
                st
            };
            let mut at = view.start.max(0).div_euclid(step) * step;
            while at <= view.end && marks.len() < 400 {
                marks.push((at, true));
                at += step;
            }
        }
        TimeFormat::FeetFrames => {
            let foot_px = rate.samples_per_frame(sr) * 16.0 / spp;
            let every = [1_i64, 2, 5, 10, 20, 50, 100, 200, 500, 1_000].into_iter().find(|n| *n as f64 * foot_px >= 70.0).unwrap_or(2_000);
            let step = every * 16;
            let origin = s.feet_frames_start();
            let first = rate.frames_at(view.start, sr).saturating_add(origin);
            let mut frame = first.saturating_sub(first.rem_euclid(step));
            while marks.len() < 400 {
                let at = rate.samples_at_frame(frame.saturating_sub(origin), sr);
                if at > view.end {
                    break;
                }
                marks.push((at, true));
                frame = frame.saturating_add(step);
            }
        }
        _ => {
            let step = nice_step(spp, sr.as_f64(), 70.0).max(1);
            let mut at = view.start.max(0).div_euclid(step) * step;
            while at <= view.end && marks.len() < 400 {
                marks.push((at, true));
                let sub = step / 4;
                if sub > 0 && (sub as f64 / spp) > 8.0 {
                    for k in 1..4 {
                        marks.push((at + sub * k, false));
                    }
                }
                at += step;
            }
        }
    }
    for (at, major) in marks {
        let x = x_of(s, tl, at);
        if major {
            painter.line_segment([pos2(x, row.min.y + 2.0), pos2(x, row.max.y)], Stroke::new(1.0, t.ruler_tick));
            let label = match f {
                TimeFormat::BarsBeats => s.tempo.bar_beat_at(at, sr).bar.saturating_add(s.bar_number_offset()).to_string(),
                TimeFormat::MinSecs => {
                    let secs = sr.seconds(at);
                    if secs.fract().abs() < 1e-9 {
                        format!("{}:{:02}", (secs / 60.0) as i64, (secs as i64) % 60)
                    } else {
                        format_position(at, f, sr, &s.tempo, rate, s.timecode_start, s.feet_frames_start())
                    }
                }
                _ => format_position(at, f, sr, &s.tempo, rate, s.timecode_start, s.feet_frames_start()),
            };
            painter.text(pos2(x + 3.0, row.center().y), Align2::LEFT_CENTER, label, regular(11.0), t.ruler_text);
        } else {
            painter.line_segment([pos2(x, row.max.y - 4.0), pos2(x, row.max.y)], Stroke::new(1.0, t.ruler_tick));
        }
    }
    if bottom {
        painter.line_segment([pos2(tl.min.x, row.max.y), pos2(tl.max.x, row.max.y)], Stroke::new(1.0, t.border));
    }
}

/// Captions over the header columns, boxed in their own row under the rulers.
pub(super) fn column_titles(ui: &Ui, s: &Session, rulers: Rect, cols: &[Column]) {
    if cols.is_empty() {
        return;
    }
    let t = Tokens::current();
    let line = Stroke::new(1.0, t.border);
    let mut x = rulers.min.x + track_header_width(s);
    let end = x + cols.iter().map(|c| c.3).sum::<f32>();
    let row = Rect::from_min_max(pos2(x, rulers.max.y - COLUMN_TITLES_H - 3.0), pos2(end, rulers.max.y));
    ui.painter().rect_filled(row, 0.0, t.panel_bg2);
    ui.painter().hline(rulers.min.x..=end, row.min.y + 0.5, line);
    ui.painter().hline(rulers.min.x..=end, row.max.y - 0.5, line);
    ui.painter().vline(end - 0.5, row.y_range(), line);
    for &(_, _, title, w) in cols {
        ui.painter().vline(x + 0.5, row.y_range(), line);
        ui.painter().text(pos2(x + w / 2.0, row.center().y), Align2::CENTER_CENTER, crate::localization::text(title), bold(10.0), t.section_label);
        x += w;
    }
}

/// The Edit window view selector: which columns sit beside the track headers.
pub(super) fn views_button(app: &mut SoundApp, ui: &mut Ui, rulers: Rect) {
    let r = Rect::from_min_size(rulers.min + vec2(6.0, 5.0), vec2(50.0, 18.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
    let resp = crate::widgets::selector_box(&mut child, r.width(), r.height(), crate::localization::text("Views"), Tokens::current().text);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, child.is_enabled(), crate::localization::text("Views")));
    let resp = resp.on_hover_text(crate::localization::text("Columns beside the track headers: inserts, sends, I/O…"));
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let shown = edit_columns(app.engine.session());
        for (id, label, _, _) in COLUMNS {
            if ui.add(egui::Button::new(label).selected(shown.iter().any(|c| c.0 == id))).clicked() {
                let _ = app.run(&format!("view.edit_{id}"), json!({}));
            }
        }
        let mut pinned = soundcraft_engine::cmd::pinned_tracks_visible(app.engine.session());
        if ui.checkbox(&mut pinned, crate::localization::text("Pinned Tracks")).changed() {
            let _ = app.run("view.edit_pinned_tracks", json!({"value": pinned}));
            ui.close();
        }
        let focus = egui::Button::new(crate::localization::text("Switch Track Region Focus")).shortcut_text(super::TRACK_REGION_FOCUS_SHORTCUT);
        if ui.add_enabled(super::can_switch_track_region(app), focus).clicked() {
            let _ = app.run(super::TRACK_REGION_FOCUS_COMMAND, json!({}));
            ui.close();
        }
        ui.separator();
        ui.menu_button(crate::localization::text("Timeline Spacing"), |ui| {
            let current = TimelineScale::for_session(app.engine.session());
            for (scale, label) in [(TimelineScale::Samples, "Sample spacing"), (TimelineScale::Musical, "Musical spacing")] {
                if ui.radio(current == scale, crate::localization::text(label)).clicked() {
                    let _ = app.run("view.timeline_scale", json!({"scale": scale.id()}));
                    ui.close();
                }
            }
        });
        if ui.button(crate::localization::text("All")).clicked() {
            let _ = app.run("view.edit_all", json!({}));
        }
        if ui.button(crate::localization::text("Minimal")).clicked() {
            let _ = app.run("view.edit_minimal", json!({}));
        }
    });
}
