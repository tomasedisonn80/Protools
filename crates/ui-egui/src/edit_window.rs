//! The Edit window: toolbar, rulers, track headers and playlists.

use crate::dialogs::Dialog;
use crate::spot::Spot;
use crate::theme::{Tokens, bold, clip_colors, regular, rgb};
use crate::widgets::{groove, meter_pos, raised_key, shade};
use crate::{Gesture, SoundApp, toolbar};
use egui::{Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;
use soundcraft_engine::edit as ops;
use soundcraft_model::{AutoParam, Clip, ClipContent, ClipId, EditMode, Session, Tool, Track, TrackHeight, TrackId, TrackKind};
use soundcraft_time::{GridValue, NoteValue, Range, Samples, TimeFormat, format_position};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

mod automation;
mod clips;
mod drag;
mod elastic_analysis;
mod header;
mod input;
mod layout;
mod overlay;
mod playlist_visibility;
mod rulers;
mod scroll;
mod tempo_draft;
pub(crate) mod tempo_editor;
mod tracks;
mod universe;
mod zoom_drag;

#[cfg(test)]
use automation::automation_id;
pub(crate) use clips::draw_clip_labels;
pub use clips::strip_silence_stroke;
#[cfg(test)]
use clips::{
    ClipCut, PILL_BG, PILL_HEIGHT, PILL_INSET, PILL_MIN_WIDTH, PILL_PAD, clip_cut, clip_cut_in, clip_cuts, clip_marks, fade_curve_points,
    marks_pill_left, name_pill_width,
};
use drag::drive_drag;
#[cfg(test)]
use drag::fade_drag_range;
#[cfg(test)]
use header::{header_column, header_selector};
pub use input::{CLIP_FADER_TRAVEL, clip_gain_icon};
#[cfg(test)]
use input::{clip_at, fade_midpoint};
use layout::COLUMN_TITLES_H;
pub(crate) use layout::PINNED_AREA_HEIGHTS;
#[cfg(test)]
use layout::lane_rect;
pub use layout::{
    COLUMN_W, EditLayout, HEADER_W, LANE_H, RULER_H, edit_columns, header_width, meter_channels, meter_width, rect, sample_at, track_header_width,
    track_height, x_of,
};
use overlay::overlay;
#[cfg(test)]
use overlay::playhead_colour;
pub(crate) use playlist_visibility::PlaylistVisibility;
pub use rulers::ruler_height;
#[cfg(test)]
use rulers::{arrow_half, selection_marker_colour, selection_markers};
use rulers::{column_titles, draw_rulers, views_button};
pub use scroll::zoom_toggle;
#[cfg(test)]
use scroll::{FollowFrame, follow_update};
use scroll::{follow_zoom_toggle, hscrollbar, scroll_and_zoom, scroll_into_view};
pub(crate) use tracks::{
    batch_rename_track_item, click_track, create_track_context_menu, create_track_from_last, height_targets, playlist_selection_filter_item,
    track_context_menu,
};
use tracks::{in_edit_window, track_row};
use universe::universe;

impl SoundApp {
    pub(crate) fn cancel_zoom_once(&mut self) {
        if std::mem::take(&mut self.edit_layout.zoom_once) && matches!(self.gesture, Some(Gesture::ZoomBox { .. })) {
            self.gesture = None;
        }
    }
}

pub(crate) const TRACK_REGION_FOCUS_COMMAND: &str = "ui.focus_other_track_region";
pub(crate) const TRACK_REGION_FOCUS_SHORTCUT: &str = "Alt+Shift+F6";

pub(crate) fn can_switch_track_region(app: &SoundApp) -> bool {
    let layout = &app.edit_layout;
    app.ui.window == crate::MainWindow::Edit && layout.pinned_rows > 0 && layout.pinned_rows < layout.rows.len()
}

pub(crate) fn switch_track_region(app: &mut SoundApp) -> Result<serde_json::Value, String> {
    let Some(ctx) = app.docking_context.as_ref().filter(|_| can_switch_track_region(app)) else {
        return Err(crate::localization::text("Show both track regions to switch focus.").into());
    };
    let layout = &mut app.edit_layout;
    let current = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.widget_rect_last_pass(id)).map(|widget| widget.rect.center());
    let in_pinned = current.is_some_and(|point| {
        layout
            .rows
            .iter()
            .take(layout.pinned_rows)
            .enumerate()
            .any(|(index, (_, row))| layout.visible_row(index, *row).is_some_and(|visible| visible.contains(point)))
    });
    let indices = if in_pinned { layout.pinned_rows..layout.rows.len() } else { 0..layout.pinned_rows };
    // The options control is in the first fourteen points of the track header. If every available
    // header is clipped, move the first track in the destination region into view before focusing it.
    let visible = indices.clone().find(|&index| {
        let row = layout.rows[index].1;
        layout.visible_row(index, row).is_some_and(|visible| visible.top() <= row[1] + 2.0 && visible.bottom() >= row[1] + 12.0)
    });
    let track = TrackId(layout.rows[visible.unwrap_or(indices.start)].0);
    if visible.is_none() {
        app.edit_scroll_into_view = Some(track);
    }
    layout.focus_options_for = Some(track);
    ctx.request_repaint();
    Ok(json!({"track": track, "region": if in_pinned { "scrolling" } else { "pinned" }}))
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    if ui.input(|i| !i.focused || i.key_pressed(egui::Key::Escape)) {
        app.cancel_zoom_once();
    }
    zoom_drag::update(app, ui.ctx());
    drive_drag(app, ui.ctx());
    egui::Panel::top("edit_toolbar").exact_size(toolbar::HEIGHT).frame(egui::Frame::NONE.fill(t.toolbar_bg)).show(ui, |ui| toolbar::show(app, ui));
    egui::Panel::bottom("edit_status").exact_size(22.0).frame(egui::Frame::NONE.fill(t.toolbar_bg)).show(ui, |ui| status_bar(app, ui));
    egui::Panel::bottom("lower_dock_tabs").exact_size(22.0).frame(egui::Frame::NONE.fill(t.panel_bg2)).show(ui, |ui| dock_tabs(app, ui));
    if app.ui.show_universe {
        universe(app, ui);
    }
    crate::docking::show(app, ui, crate::MainWindow::Edit);
}

/// Three dock toggle tabs for MIDI Editor, Memory Locations and Undo History.
fn dock_tabs(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let r = ui.max_rect();
    let mut x = r.min.x + 10.0;
    for (label, on, id) in [
        ("MIDI EDITOR", app.ui.show_midi_editor, "window.midi_editor"),
        ("MEMORY LOCATIONS", app.ui.show_memory_locations, "window.memory_locations"),
        ("UNDO HISTORY", app.ui.show_undo_history, "window.undo_history"),
    ] {
        let g = ui.painter().layout_no_wrap(crate::localization::text(label).to_string(), bold(10.5), if on { Color32::WHITE } else { t.text_dim });
        let tr = Rect::from_min_size(pos2(x, r.min.y + 2.0), vec2(g.size().x + 16.0, r.height() - 4.0));
        if on {
            ui.painter().rect_filled(tr, 3.0, t.accent_dark);
        }
        ui.painter().galley(pos2(tr.min.x + 8.0, tr.center().y - g.size().y * 0.5), g, Color32::WHITE);
        if ui.interact(tr, ui.scope_id().with(("dock", label)), Sense::click()).clicked() {
            let _ = app.run(id, json!({}));
        }
        x = tr.max.x + 6.0;
    }
}

fn status_bar(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let r = ui.max_rect();
    let s = app.engine.session();
    let depth = match s.bit_depth {
        soundcraft_model::BitDepthSetting::Int16 => crate::localization::text("16-bit"),
        soundcraft_model::BitDepthSetting::Int24 => crate::localization::text("24-bit"),
        soundcraft_model::BitDepthSetting::Float32 => crate::localization::text("32-bit float"),
    };
    let tracks = if s.tracks.len() == 1 { crate::localized_format!("1 track") } else { crate::localized_format!("{n} tracks", n = s.tracks.len()) };
    let status = app
        .engine
        .scene_playback_name()
        .map(|name| format!("{}: {name}", crate::localization::text("Sketch")))
        .or_else(|| app.engine.playlist_range_name().map(|name| crate::localized_format!("Auditioning take {}", name)));
    let status = status.as_deref().unwrap_or(&app.ui.status);
    if !status.is_empty() {
        let response = ui.interact(r, ui.scope_id().with("edit_status_message"), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
    let mut left = crate::localized_format!("{} · {} Hz · {} · {} · {}", s.name, s.sample_rate.hz(), depth, tracks, status);
    soundcraft_model::truncate_chars(&mut left, 4 * soundcraft_model::MAX_NAME_CHARS);
    ui.painter().text(pos2(r.min.x + 10.0, r.center().y), Align2::LEFT_CENTER, left, regular(11.0), t.text_dim);
    let undo = app.engine.undo_label().map_or(String::new(), |l| crate::localized_format!("Undo {l}", l = crate::localization::text(l)));
    ui.painter().text(
        pos2(r.max.x - 10.0, r.center().y),
        Align2::RIGHT_CENTER,
        if app.frame_ms < 50.0 { crate::localized_format!("{undo}   {ms:.1} ms/frame", undo = undo, ms = app.frame_ms) } else { undo },
        regular(11.0),
        t.text_dim,
    );
}

pub(crate) fn main_area(app: &mut SoundApp, ui: &mut Ui) {
    let session = app.engine.session();
    let mut ruler_height_total = session.edit.rulers.iter().map(|ruler| ruler_height(ruler)).sum::<f32>();
    if session.edit.flag("view.ruler.tempo_editor") && session.edit.rulers.iter().any(|ruler| ruler == "tempo") {
        ruler_height_total += ruler_height("tempo_editor");
    }
    let minimum = vec2(header_width(session, &edit_columns(session)) + 64.0, ruler_height_total + 100.0);
    crate::docking::minimum_body(ui, minimum, |ui| main_area_content(app, ui));
}

/// Lay out the Edit window: rulers, track headers and lanes, empty-area selection, overlays and both scrollbars.
fn main_area_content(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let full = ui.max_rect();
    let rulers: Vec<String> = app.engine.session().edit.rulers.clone();
    let mut rulers = rulers;
    if app.engine.session().edit.flag("view.ruler.tempo_editor")
        && let Some(i) = rulers.iter().position(|r| r == "tempo")
    {
        rulers.insert(i + 1, "tempo_editor".into());
    }
    let cols = edit_columns(app.engine.session());
    let titles_h = if cols.is_empty() { 0.0 } else { COLUMN_TITLES_H };
    let rulers_h = rulers.iter().map(|r| ruler_height(r)).sum::<f32>() + 6.0 + titles_h;
    let hscroll_h = 14.0;
    let head_w = track_header_width(app.engine.session());
    let hw = head_w + cols.iter().map(|c| c.3).sum::<f32>();
    let header = Rect::from_min_max(full.min, pos2(full.min.x + hw, full.max.y - hscroll_h));
    let tl = Rect::from_min_max(pos2(full.min.x + hw, full.min.y + rulers_h), pos2(full.max.x - 12.0, full.max.y - hscroll_h));
    let rulers_rect = Rect::from_min_max(pos2(full.min.x, full.min.y), pos2(full.max.x, full.min.y + rulers_h));
    app.edit_layout.timeline = [tl.min.x, tl.min.y, tl.max.x, tl.max.y];
    ui.painter().rect_filled(full, 0.0, t.window_bg);
    let tempo_top =
        rulers.iter().position(|r| r == "tempo_editor").map(|i| rulers_rect.min.y + 3.0 + rulers[..i].iter().map(|r| ruler_height(r)).sum::<f32>());
    let tempo_axis = tempo_top
        .is_some_and(|top| ui.rect_contains_pointer(Rect::from_min_max(pos2(tl.min.x, top), pos2(tl.max.x, top + ruler_height("tempo_editor")))));
    let session = app.engine.session_arc();
    let pinning = soundcraft_engine::cmd::pinned_tracks_visible(&session);
    let (pinned, ordinary): (Vec<_>, Vec<_>) = session
        .tracks
        .iter()
        .filter(|track| in_edit_window(&session, track))
        .map(|track| (track, layout::displayed_track_height(track, &app.playlist_visibility, &session.edit, pinning && track.pinned) + 1.0))
        .partition(|(track, _)| pinning && track.pinned);
    let pinned_content: f32 = pinned.iter().map(|(_, height)| height).sum();
    let max_pinned = if ordinary.is_empty() { tl.height() } else { tl.height() * 0.66 };
    let requested = if !pinning {
        0.0
    } else if app.ui.pinned_area_auto_fit {
        pinned_content
    } else {
        app.ui.pinned_area_fixed_height
    };
    let pinned_height = requested.min(max_pinned.max(0.0));
    app.edit_layout.pinned_rows = pinned.len();
    app.edit_layout.pinned_bottom = tl.top() + pinned_height;
    app.edit_layout.content_h = ordinary.iter().map(|(_, height)| height).sum();
    let scrolling = app.edit_layout.scrolling_timeline();
    app.edit_layout.pinned_scroll_y = app.edit_layout.pinned_scroll_y.clamp(0.0, (pinned_content - pinned_height).max(0.0));
    follow_zoom_toggle(app);
    app.edit_layout.scroll_by(0.0, scrolling.height());
    if !tempo_axis {
        scroll_and_zoom(app, ui, full, tl, pinned_content);
    }
    draw_rulers(app, ui, rulers_rect, tl, &rulers);
    views_button(app, ui, rulers_rect);
    column_titles(ui, app.engine.session(), rulers_rect, &cols);
    if let Some(id) = app.edit_scroll_into_view.take() {
        scroll_into_view(app, id, scrolling.height());
    }
    let mut pinned_y = tl.top() - app.edit_layout.pinned_scroll_y;
    let mut ordinary_y = scrolling.top() - app.edit_layout.scroll_y;
    app.edit_layout.rows.clear();
    for (group, y) in [(pinned, &mut pinned_y), (ordinary, &mut ordinary_y)] {
        for (track, height) in group {
            app.edit_layout.rows.push((track.id.0, [full.min.x, *y, tl.max.x, *y + height - 1.0]));
            *y += height;
        }
    }
    let content_h = app.edit_layout.content_h;
    let clip_rect = Rect::from_min_max(pos2(full.min.x, tl.min.y), pos2(full.max.x, tl.max.y));
    let grid = clips::GridLines::new(app.engine.session(), tl);
    let grid_revision = app.engine.revision;
    let marker_session = app.engine.session_arc();
    let mut track_markers: BTreeMap<TrackId, Vec<_>> = BTreeMap::new();
    if marker_session.edit.flag("view.marker.track_lane") {
        for marker in &marker_session.markers {
            if let Some(track) = marker.track
                && soundcraft_engine::cmd::track_marker_visibility(&marker_session, track)
            {
                track_markers.entry(track).or_default().push(marker);
            }
        }
    }
    let monitored = marker_session
        .tracks
        .iter()
        .any(|track| track.view == soundcraft_model::VOLUME_COMPOSITE_VIEW && in_edit_window(&marker_session, track))
        .then(|| app.playback_session());
    let rows = tracks::TrackRows { tl, cols: &cols, grid: &grid, monitored: monitored.as_deref() };
    for (index, (id, r)) in app.edit_layout.rows.clone().into_iter().enumerate() {
        let row = rect(r);
        let region = app.edit_layout.row_region(index, clip_rect).intersect(ui.clip_rect());
        if row.intersect(region).is_positive() {
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("edit_track", id)).max_rect(row));
            child.set_clip_rect(region);
            let track = TrackId(id);
            track_row(app, &mut child, track, row, &rows);
            if let Some(markers) = track_markers.get(&track) {
                draw_track_markers(app, &mut child, &marker_session, row, tl, markers);
            }
        }
    }
    // Keep one consistent grid snapshot during this pass, then refresh after a row edits it.
    if app.engine.revision != grid_revision {
        ui.ctx().request_repaint();
    }
    // Below the tracks a click clears the selection and a double-click creates a track.
    if pinned_height > 0.0 && scrolling.height() > 0.0 {
        ui.painter().hline(full.x_range(), scrolling.top(), Stroke::new(2.0, t.border));
        if !app.ui.pinned_area_auto_fit {
            resize_pinned_region(app, ui, full, scrolling.top(), pinned_height, max_pinned);
        }
    }
    let empty = Rect::from_min_max(pos2(full.min.x, ordinary_y.max(scrolling.top()).min(tl.bottom())), tl.max);
    if empty.height() > 4.0 {
        let resp = ui.interact(empty, ui.scope_id().with("empty"), Sense::click());
        if resp.double_clicked() {
            create_track_from_last(app, ui.input(|i| i.modifiers.shift));
        } else if resp.clicked() {
            let _ = app.run("edit.select_none", json!({}));
        }
        resp.context_menu(|ui| create_track_context_menu(app, ui));
    }
    overlay(app, ui, tl, Rect::from_min_max(pos2(tl.min.x, rulers_rect.min.y), tl.max));
    let _ = header;
    // Horizontal scrollbar.
    let sb = Rect::from_min_max(pos2(tl.min.x, full.max.y - hscroll_h), pos2(tl.max.x, full.max.y));
    hscrollbar(app, ui, sb, tl);
    // Vertical scrollbar gutter.
    let vs = Rect::from_min_max(pos2(tl.max.x, scrolling.top()), pos2(full.max.x, tl.max.y));
    ui.painter().rect_filled(vs, 0.0, t.panel_bg);
    if scrolling.height() > 0.0 && content_h > scrolling.height() {
        let frac = scrolling.height() / content_h;
        let off = app.edit_layout.scroll_y / content_h;
        let thumb = Rect::from_min_size(pos2(vs.min.x + 2.0, vs.min.y + vs.height() * off), vec2(vs.width() - 4.0, (vs.height() * frac).max(20.0)));
        ui.painter().rect_filled(thumb, 3.0, t.button_hi);
        let resp = ui.interact(vs, ui.scope_id().with("vscroll"), Sense::drag());
        if resp.dragged() {
            app.edit_layout.scroll_by(resp.drag_delta().y / frac, scrolling.height());
        }
    }
}

fn resize_pinned_region(app: &mut SoundApp, ui: &mut Ui, full: Rect, top: f32, height: f32, max: f32) {
    let handle = full.with_min_y(top - 3.0).with_max_y(top + 3.0);
    let response = ui.interact(handle, ui.scope_id().with("pinned_area_splitter"), Sense::drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Splitter, ui.is_enabled(), crate::localization::text("Resize pinned track area")));
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if response.dragged() {
        let minimum = *PINNED_AREA_HEIGHTS.start();
        let maximum = max.clamp(minimum, *PINNED_AREA_HEIGHTS.end());
        app.ui.pinned_area_fixed_height = (height + response.drag_delta().y).clamp(minimum, maximum);
        ui.ctx().request_repaint();
    }
    app.recent_changed |= response.drag_stopped();
}

fn draw_track_markers(app: &mut SoundApp, ui: &mut Ui, s: &Session, row: Rect, tl: Rect, markers: &[&soundcraft_model::MemoryLocation]) {
    let lane = Rect::from_min_max(pos2(tl.min.x, row.min.y + 1.0), pos2(tl.max.x, row.max.y.min(row.min.y + 15.0)));
    let painter = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
    let t = Tokens::current();
    for m in markers {
        let x = x_of(s, tl, m.start);
        if !lane.x_range().contains(x) {
            continue;
        }
        let track_color = if s.edit.flag("view.marker.track_lane_color") { m.track.and_then(|id| s.track(id)).map(|t| t.color) } else { None };
        let color = m.color.or(track_color).map_or(Color32::from_rgb(232, 200, 64), rgb);
        let name = painter.layout_no_wrap(m.name.clone(), bold(10.0), t.marker_text);
        let hit = Rect::from_min_max(pos2(x - 3.0, lane.min.y), pos2(x + name.size().x + 10.0, lane.max.y)).intersect(lane);
        painter.rect_filled(hit, 2.0, t.marker_ruler);
        painter.add(Shape::convex_polygon(
            vec![pos2(x - 3.0, lane.min.y + 2.0), pos2(x + 5.0, lane.min.y + 2.0), pos2(x, lane.max.y - 2.0)],
            color,
            Stroke::NONE,
        ));
        painter.galley(pos2(x + 7.0, lane.center().y - name.size().y * 0.5), name, t.marker_text);
        let response = ui.interact(hit, ui.scope_id().with(("track_marker", m.id.0)), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &m.name));
        if response.double_clicked() {
            app.dialogs.open_rename_marker(m.id, &m.name);
        } else if response.clicked() {
            let _ = app.run("markers.recall", json!({"id": m.id.0, "extend": ui.input(|i| i.modifiers.shift)}));
        }
    }
}

#[cfg(test)]
mod tests;
