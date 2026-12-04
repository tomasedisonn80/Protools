use super::{
    Align2, Color32, Rect, Sense, SoundApp, Stroke, Tokens, Ui, bold, gutter_scroll, json, panel_header, pos2, regular, rgb, vec2,
    with_pending_offset,
};
use soundcraft_engine::group_keys::GroupKey;
use soundcraft_model::{Group, Session, Track, TrackId};
use std::collections::HashSet;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GroupFilter {
    #[default]
    All,
    Edit,
    Mix,
}

impl GroupFilter {
    fn includes(self, group: &Group) -> bool {
        match self {
            Self::All => true,
            Self::Edit => group.edit,
            Self::Mix => group.mix,
        }
    }
}

fn group_filter_menu(ui: &mut Ui, header: Rect) -> GroupFilter {
    let key = egui::Id::unique("group_list_filter");
    let mut filter: GroupFilter = ui.ctx().data(|data| data.get_temp(key)).unwrap_or_default();
    let options = Rect::from_center_size(pos2(header.max.x - 13.0, header.center().y), vec2(18.0, 18.0));
    let menu = crate::widgets::icon_button(
        &mut ui.new_child(egui::UiBuilder::new().max_rect(options)),
        options.size(),
        "triangle_down",
        filter != GroupFilter::All,
        "Filter Groups",
    );
    egui::Popup::menu(&menu).show(|ui| {
        for (kind, label) in [(GroupFilter::All, "All Groups"), (GroupFilter::Edit, "Edit Groups"), (GroupFilter::Mix, "Mix Groups")] {
            if ui.selectable_value(&mut filter, kind, crate::localization::text(label)).clicked() {
                ui.close();
            }
        }
    });
    ui.ctx().data_mut(|data| data.insert_temp(key, filter));
    filter
}

fn group_keyboard_button(ui: &mut Ui, header: Rect) -> egui::Response {
    let rect = Rect::from_center_size(pos2(header.max.x - 38.0, header.center().y), vec2(24.0, 18.0));
    let mut button = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let response = button.add_sized(rect.size(), egui::Button::new("a-z"));
    let label = crate::localization::text("Group Keyboard Focus");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if response.clicked() {
        response.request_focus();
    }
    response.on_hover_text(label)
}

fn group_letter_press(event: &egui::Event) -> Option<char> {
    let egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } = event else { return None };
    if modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.mac_cmd {
        return None;
    }
    let [letter] = key.name().as_bytes() else { return None };
    letter.is_ascii_alphabetic().then(|| char::from(letter.to_ascii_lowercase()))
}

fn handle_group_keys(app: &mut SoundApp, ctx: &egui::Context, filter: GroupFilter) {
    if crate::framework::overlay_open(app, ctx) || ctx.text_edit_focused() {
        return;
    }
    let letters =
        ctx.input(|input| if input.pointer.any_pressed() { Vec::new() } else { input.events.iter().filter_map(group_letter_press).collect() });
    for letter in letters {
        let id = app
            .engine
            .session()
            .groups
            .iter()
            .find(|group| filter.includes(group) && group.letter == letter && GroupKey::of(group).unbanked())
            .map(|group| group.id);
        if let Some(id) = id {
            let _ = app.run("track.group_toggle", json!({"group": id}));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupSelection {
    None,
    Partial,
    MembersOnly,
    MembersAndOthers,
}

fn group_selection(members: &[TrackId], selected: &HashSet<TrackId>) -> GroupSelection {
    let contained = selected.iter().filter(|id| members.contains(id)).count();
    if contained == 0 {
        GroupSelection::None
    } else if members.iter().any(|id| !selected.contains(id)) {
        GroupSelection::Partial
    } else if contained < selected.len() {
        GroupSelection::MembersAndOthers
    } else {
        GroupSelection::MembersOnly
    }
}

fn draw_group_selection(ui: &Ui, row: Rect, response: &egui::Response, state: GroupSelection) -> Rect {
    let (label, description) = match state {
        GroupSelection::None => (None, "No group tracks selected"),
        GroupSelection::Partial => (Some("Partial"), "Some group tracks selected"),
        GroupSelection::MembersOnly => (Some("All"), "Only the group tracks are selected"),
        GroupSelection::MembersAndOthers => (Some("All + Others"), "The group tracks and other tracks are selected"),
    };
    let description = crate::localization::text(description);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(description));
    let Some(label) = label else { return row };
    response.clone().on_hover_text(description);
    let t = Tokens::current();
    let painter = ui.painter().with_clip_rect(row);
    let galley = painter.layout_no_wrap(crate::localization::text(label).to_owned(), regular(10.0), t.text);
    let left = (row.max.x - 4.0 - galley.size().x).max(row.min.x + 30.0);
    let position = pos2(left, row.center().y - galley.size().y * 0.5);
    painter.galley(position, galley, t.text);
    row.with_max_x(left - 4.0)
}

fn list_depth(s: &Session, track: &Track) -> Option<usize> {
    let mut current = track.folder;
    let mut seen = Vec::new();
    while let Some(parent) = current.and_then(|id| s.track(id)) {
        if !parent.folder_open {
            return None;
        }
        if seen.contains(&parent.id) {
            break;
        }
        seen.push(parent.id);
        current = parent.folder;
    }
    Some(seen.len())
}

struct TrackRow {
    id: TrackId,
    name: String,
    shown: bool,
    color: [u8; 3],
    selected: bool,
    depth: usize,
    folder_open: Option<bool>,
}

/// Drag a Tracks list row to reorder the tracks: a line marks the gap it will land in.
fn drag_track(app: &mut SoundApp, ui: &Ui, row: Rect, id: TrackId, order: &[TrackId], dropped: bool) {
    let s = app.engine.session();
    let (Some(from), Some(p)) = (order.iter().position(|track| *track == id), ui.ctx().pointer_latest_pos()) else { return };
    let spacing = ui.spacing().item_spacing.y;
    let pitch = row.height() + spacing;
    let gap = (from as f32 + ((p.y - row.center().y) / pitch).floor() + 1.0).clamp(0.0, order.len() as f32);
    if dropped {
        let gap = gap as usize;
        if gap != from
            && gap != from + 1
            && let Some(original) = s.track_index(id)
        {
            let next = order.get(gap).and_then(|track| s.track_index(*track)).unwrap_or(s.tracks.len());
            let to = if next > original { next - 1 } else { next };
            let _ = app.run("track.move", json!({"track": id, "to": to}));
        }
    } else {
        let y = row.min.y + (gap - from as f32) * pitch - spacing / 2.0;
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        ui.ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("track_list_reorder")))
            .line_segment([pos2(row.min.x, y), pos2(row.max.x, y)], Stroke::new(2.0, Tokens::current().accent));
    }
}

fn draw_track_row(app: &mut SoundApp, ui: &mut Ui, row: &TrackRow, order: &[TrackId]) {
    let t = Tokens::current();
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, row.selected, &row.name));
    if row.selected {
        ui.painter().rect_filled(r, 0.0, t.row_selected);
    }
    let dot = Rect::from_center_size(pos2(r.min.x + 10.0, r.center().y), vec2(8.0, 8.0));
    let dresp = ui.interact(dot.expand(3.0), ui.scope_id().with(("vis", row.id)), Sense::click());
    ui.painter().circle(dot.center(), 3.5, if row.shown { t.visible_dot } else { Color32::TRANSPARENT }, Stroke::new(1.0, t.text_dim));
    if dresp.clicked() {
        let _ = app.run("track.hide", json!({"track": row.id, "hidden": row.shown}));
    }
    ui.painter().rect_filled(Rect::from_min_size(pos2(r.min.x + 20.0, r.min.y + 3.0), vec2(4.0, 11.0)), 0.0, rgb(row.color));
    let name_x = r.min.x + 30.0 + row.depth.min(8) as f32 * 10.0;
    let color = if row.shown { t.text } else { t.text_dim };
    let label_x = if let Some(open) = row.folder_open {
        let control = Rect::from_center_size(pos2(name_x - 1.0, r.center().y), vec2(14.0, r.height()));
        let toggle = ui.interact(control, ui.scope_id().with(("folder", row.id)), Sense::click());
        let label = if open {
            crate::localized_format!("Collapse members of {}", row.name)
        } else {
            crate::localized_format!("Expand members of {}", row.name)
        };
        toggle.widget_info(|| egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, ui.is_enabled(), &label));
        ui.ctx().accesskit_node_builder(toggle.id, |node| node.set_expanded(open));
        egui::collapsing_header::paint_default_icon(ui, if open { 1.0 } else { 0.0 }, &toggle);
        if toggle.on_hover_text(label).clicked() {
            let _ = app.run("track.folder_toggle", json!({"track": row.id}));
        }
        name_x + 7.0
    } else {
        name_x
    };
    ui.painter().with_clip_rect(r).text(pos2(label_x, r.center().y), Align2::LEFT_CENTER, &row.name, regular(11.5), color);
    if resp.clicked() {
        crate::edit_window::click_track(app, row.id, ui.input(|i| i.modifiers), |s, track| list_depth(s, track).is_some());
    }
    let session = app.engine.session_arc();
    if let Some(track) = session.track(row.id).filter(|track| track.playlists.len() > 1 || (row.selected && app.engine.header_tracks().len() > 1)) {
        resp.context_menu(|ui| {
            crate::edit_window::batch_rename_track_item(app, ui, row.id);
            if track.playlists.len() > 1 {
                alternate_lane_items(app, ui, track);
            }
        });
    }
    if resp.dragged() || resp.drag_stopped() {
        drag_track(app, ui, r, row.id, order, resp.drag_stopped());
    }
}

fn alternate_lane_items(app: &mut SoundApp, ui: &mut Ui, track: &Track) {
    ui.label(crate::localization::text("Alternate Playlist Lanes"));
    crate::edit_window::playlist_selection_filter_item(app, ui, track);
    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
        for (index, playlist) in track.playlists.iter().enumerate().filter(|(index, _)| *index != track.active_playlist) {
            let mut shown = app.playlist_visibility.is_shown(track, index);
            if ui.push_id(index, |ui| ui.checkbox(&mut shown, &playlist.name)).inner.changed() {
                app.playlist_visibility.set_shown(track, index, shown);
            }
        }
    });
}

fn draw_all_group_row(app: &mut SoundApp, ui: &mut Ui) -> bool {
    let t = Tokens::current();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::hover());
    let toggle_rect = Rect::from_center_size(pos2(r.min.x + 11.0, r.center().y), vec2(16.0, r.height()));
    let toggle = ui.interact(toggle_rect, ui.scope_id().with("group_all_mix"), Sense::click());
    let active = app.engine.session().edit.flag(soundcraft_model::ALL_MIX_GROUP_ACTIVE);
    let description = crate::localization::text("Link Same-Type Tracks");
    toggle.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), active, description));
    let color = if active { t.visible_dot } else { Color32::TRANSPARENT };
    ui.painter().circle(toggle_rect.center(), 4.0, color, Stroke::new(1.0, t.text_dim));
    let toggle = toggle.on_hover_text(description);
    if toggle.clicked() {
        let _ = app.run("track.group_all", json!({"active": !active}));
    }

    ui.painter().text(pos2(r.min.x + 30.0, r.center().y), Align2::LEFT_CENTER, crate::localization::text("<ALL>"), regular(11.5), t.text);
    let all = ui.interact(r.with_min_x(toggle_rect.max.x), ui.scope_id().with("group_all"), Sense::click());
    all.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), crate::localization::text("<ALL>")));
    if all.double_clicked() {
        let _ = app.run("edit.select_all", json!({}));
    }
    all.context_menu(|ui| {
        if ui.button(crate::localization::text("New Group…")).clicked() {
            let _ = app.dialogs.open_for_command(&app.engine, "track.group");
            ui.close();
        }
        if ui.button(crate::localization::text("Shared Group Link Settings")).clicked() {
            let _ = app.dialogs.open_for_command(&app.engine, "track.group_shared_links");
            ui.close();
        }
        let has_active = app.engine.session().groups.iter().any(|group| group.active);
        if ui.add_enabled(has_active, egui::Button::new(crate::localization::text("Delete Active Groups"))).clicked() {
            let _ = app.run("track.delete_active_groups", json!({}));
            ui.close();
        }
    });
    all.has_focus() || toggle.has_focus()
}

fn group_suspension(app: &mut SoundApp, ui: &mut Ui) {
    let mut suspended = app.engine.session().edit.flag(soundcraft_model::GROUPS_SUSPENDED);
    if ui.checkbox(&mut suspended, crate::localization::text("Suspend Groups")).changed() {
        let _ = app.run("track.group_suspend", json!({"suspended": suspended}));
    }
}

/// The strip down the Tracks panel's right edge: the lists' scroll bars, and a clear line between
/// the panel and the window beside it.
const GUTTER_W: f32 = 10.0;

/// Tracks and Groups panels: headers, track and group lists, and their scrollbars in the panel gutter.
pub fn tracks_and_groups(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let full = ui.max_rect();
    let gutter = full.with_min_x(full.max.x - GUTTER_W);
    ui.painter().rect_filled(gutter, 0.0, t.panel_bg.lerp_to_gamma(t.text_dim, 0.15));
    ui.painter().vline(gutter.min.x + 0.5, full.y_range(), Stroke::new(1.0, t.border));
    ui.painter().vline(gutter.max.x - 0.5, full.y_range(), Stroke::new(1.0, t.border));
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(full.with_max_x(gutter.min.x)));
    let total = ui.available_height();
    let header = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 22.0));
    panel_header(ui, "TRACKS");
    let options = Rect::from_center_size(pos2(header.max.x - 35.0, header.center().y), vec2(18.0, 18.0));
    let menu = crate::widgets::icon_button(
        &mut ui.new_child(egui::UiBuilder::new().max_rect(options)),
        options.size(),
        "triangle_down",
        false,
        "Track List Options",
    );
    egui::Popup::menu(&menu).show(|ui| {
        let enabled = soundcraft_engine::find_command("track.show_in_selection").is_some_and(|command| (command.enabled)(&app.engine).is_ok());
        let label = crate::localization::text("Show Tracks with Clips in Selection");
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            let _ = app.run("track.show_in_selection", json!({}));
            ui.close();
        }
        ui.separator();
        let enabled = app.engine.session().tracks.len() > 1;
        for (label, by) in [("Sort Tracks by Name", "name"), ("Sort Tracks by Type", "type")] {
            if ui.add_enabled(enabled, egui::Button::new(crate::localization::text(label))).clicked() {
                let _ = app.run("track.sort", json!({"by": by}));
                ui.close();
            }
        }
    });
    let plus = Rect::from_center_size(pos2(header.max.x - 13.0, header.center().y), vec2(18.0, 18.0));
    let tip = crate::localized_format!("New Tracks… ({})", crate::shortcuts::display_shortcut("Cmd+Shift+N", ui.ctx().os().is_mac()));
    if crate::widgets::icon_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(plus)), plus.size(), "plus", false, &tip).clicked() {
        let _ = app.dialogs.open_for_command(&app.engine, "track.new");
    }
    let tracks: Vec<_> = {
        let s = app.engine.session();
        s.tracks
            .iter()
            .filter_map(|track| {
                Some(TrackRow {
                    id: track.id,
                    name: track.name.clone(),
                    shown: !track.hidden,
                    color: track.color,
                    selected: soundcraft_model::header_selection::contains(&s.edit, track.id),
                    depth: list_depth(s, track)?,
                    folder_open: track.is_folder().then_some(track.folder_open),
                })
            })
            .collect()
    };
    let order: Vec<_> = tracks.iter().map(|track| track.id).collect();
    let hidden = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
    let lists = with_pending_offset(egui::ScrollArea::vertical().id_salt("tracks_scroll"), ui, "tracks_scroll")
        .max_height(total * 0.62)
        .auto_shrink([false, false])
        .scroll_bar_visibility(hidden);
    let out = lists.show(ui, |ui| {
        for track in &tracks {
            draw_track_row(app, ui, track, &order);
        }
    });
    gutter_scroll(ui, gutter, &out);
    ui.add_space(4.0);
    let group_header = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 22.0));
    panel_header(ui, "GROUPS");
    let filter = group_filter_menu(ui, group_header);
    let focus_button = group_keyboard_button(ui, group_header);
    group_suspension(app, ui);
    let s = app.engine.session();
    let selected = soundcraft_model::header_selection::tracks(s).into_iter().collect();
    let groups: Vec<_> = s
        .groups
        .iter()
        .filter(|group| filter.includes(group))
        .map(|group| (group.id.0, GroupKey::of(group), group.name.clone(), group.active, group.color, group_selection(&group.members, &selected)))
        .collect();
    let groups_area = with_pending_offset(egui::ScrollArea::vertical().id_salt("groups_scroll"), ui, "groups_scroll");
    let out = groups_area.auto_shrink([false, false]).scroll_bar_visibility(hidden).show(ui, |ui| {
        let mut focused = draw_all_group_row(app, ui);
        for (id, key, name, active, color, selection) in groups {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 17.0), Sense::click());
            focused |= resp.has_focus();
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, active, &name));
            if active {
                ui.painter().rect_filled(Rect::from_min_size(pos2(r.min.x + 4.0, r.min.y + 2.0), vec2(14.0, 13.0)), 1.0, rgb(color));
            }
            ui.painter().text(
                pos2(r.min.x + 11.0, r.center().y),
                Align2::CENTER_CENTER,
                key.to_string(),
                bold(10.0),
                if active { t.text_dark } else { t.text_dim },
            );
            let resp = resp.on_hover_text(key.to_string());
            let name_area = draw_group_selection(ui, r, &resp, selection);
            ui.painter().with_clip_rect(name_area).text(pos2(r.min.x + 30.0, r.center().y), Align2::LEFT_CENTER, &name, regular(11.5), t.text);
            if resp.clicked() {
                let _ = app.run("track.group_toggle", json!({"group": id}));
            }
            let members: Vec<u64> =
                app.engine.session().groups.iter().find(|g| g.id.0 == id).map(|g| g.members.iter().map(|m| m.0).collect()).unwrap_or_default();
            if resp.double_clicked() {
                let _ = app.run("track.select_headers", json!({"tracks": members, "exact": true}));
            }
            resp.context_menu(|ui| {
                if ui.button(crate::localization::text("Select Tracks in Group")).clicked() {
                    let _ = app.run("track.select_headers", json!({"tracks": members, "exact": true}));
                    ui.close();
                }
                if ui.add_enabled(!members.is_empty(), egui::Button::new(crate::localization::text("Show Only Group Tracks"))).clicked() {
                    let _ = app.run("track.group_show_only", json!({"group": id}));
                    ui.close();
                }
                let all_pinned = members.iter().all(|id| app.engine.session().track(TrackId(*id)).is_some_and(|track| track.pinned));
                let label = if all_pinned { crate::localization::text("Unpin Group Tracks") } else { crate::localization::text("Pin Group Tracks") };
                if ui.add_enabled(!members.is_empty(), egui::Button::new(label)).clicked() {
                    let _ = app.run("track.group_pin", json!({"group": id, "value": !all_pinned}));
                    ui.close();
                }
                if ui.button(crate::localization::text(if active { "Disable" } else { "Enable" })).clicked() {
                    let _ = app.run("track.group_toggle", json!({"group": id}));
                    ui.close();
                }
                if ui.button(crate::localization::text("Modify Group…")).clicked() {
                    let _ = app.dialogs.open_modify_group(&app.engine, soundcraft_model::GroupId(id));
                    ui.close();
                }
                let can_prioritize = app.engine.session().groups.first().is_some_and(|group| group.id.0 != id);
                let priority = egui::Button::new(crate::localization::text("Make Highest Priority"));
                if ui.add_enabled(can_prioritize, priority).clicked() {
                    let _ = app.run("track.group_prioritize", json!({"group": id}));
                    ui.close();
                }
                if ui.button(crate::localization::text("Duplicate Group")).clicked() {
                    let _ = app.run("track.group_duplicate", json!({"group": id}));
                    ui.close();
                }
                if ui.button(crate::localization::text("Delete Group")).clicked() {
                    let _ = app.run("track.ungroup", json!({"group": id}));
                    ui.close();
                }
            });
        }
        focused
    });
    gutter_scroll(ui, gutter, &out);
    if out.inner || focus_button.has_focus() {
        handle_group_keys(app, ui.ctx(), filter);
    }
}

#[cfg(test)]
mod tests {
    use super::{draw_all_group_row, group_suspension};
    use crate::{Services, SoundApp};
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use serde_json::json;

    #[test]
    fn suspending_groups_keeps_faders_and_clip_edits_local_until_the_prior_groups_resume() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

        let mut s = Session::default();
        let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.1; 1_024]] };
        let source = soundcraft_engine::io::add_source(&mut s, "Generated edit fixture", audio, None, FileFormat::Wav);
        let tracks = ["Lead", "Double", "Room", "Far room"].map(|name| {
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            let clip = Clip::audio(s.new_clip_id(), name, source, 0, 0, 1_024);
            soundcraft_engine::edit::place_clip(&mut s, track, clip);
            track
        });
        let [lead, double, room, far] = tracks;
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
        app.run("track.group", json!({"tracks": [lead, double], "name": "Voices"})).unwrap();
        let disabled = app.run("track.group", json!({"tracks": [room, far], "name": "Rooms"})).unwrap()["group"].clone();
        app.run("track.group_toggle", json!({"group": disabled})).unwrap();
        let groups = app.engine.session().groups.clone();
        let mut h =
            Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(|ui, app| group_suspension(app, ui), app);
        h.run_steps(3);
        let label = "Suspend Groups";
        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(2);
        assert_eq!(h.get_by_role_and_label(Role::CheckBox, label).accesskit_node().toggled(), Some(Toggled::True));
        let move_and_split = |app: &mut SoundApp, track, db, at| {
            app.move_track_fader(track, db, true);
            app.run("edit.select", json!({"track": track, "start": at, "end": at})).unwrap();
            app.run("edit.separate", json!({})).unwrap();
        };
        let levels = |app: &SoundApp| tracks.map(|id| app.engine.session().track(id).unwrap().mixer.volume_db);
        let counts = |app: &SoundApp| tracks.map(|id| app.engine.session().track(id).unwrap().clips().len());
        move_and_split(h.state_mut(), lead, -6.0, 200);
        assert_eq!(levels(h.state()), [-6.0, 0.0, 0.0, 0.0]);
        assert_eq!(counts(h.state()), [2, 1, 1, 1]);
        assert_eq!(h.state().engine.session().groups, groups);

        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(2);
        assert_eq!(h.get_by_role_and_label(Role::CheckBox, label).accesskit_node().toggled(), Some(Toggled::False));
        move_and_split(h.state_mut(), lead, -12.0, 400);
        move_and_split(h.state_mut(), room, -3.0, 300);
        assert_eq!(levels(h.state()), [-12.0, -6.0, -3.0, 0.0]);
        assert_eq!(counts(h.state()), [3, 2, 2, 1]);
        assert_eq!(h.state().engine.session().groups, groups);
    }

    #[test]
    fn all_group_row_enables_same_type_fader_gestures() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"rows": [{"name": "Lead"}, {"name": "Double"}, {"name": "Keys", "kind": "instrument"}]})).unwrap();
        app.run("mix.volume", json!({"track": "Double", "db": -6.0})).unwrap();
        let id = app.engine.session().track_by_name("Lead").unwrap().id;
        let selected = app.engine.session().edit.selected_tracks.clone();
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(
                |ui, app| {
                    draw_all_group_row(app, ui);
                },
                app,
            );
        h.run_steps(3);

        let label = "Link Same-Type Tracks";
        assert_eq!(h.get_by_role_and_label(Role::CheckBox, label).accesskit_node().toggled(), Some(Toggled::False));
        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::CheckBox, label).accesskit_node().toggled(), Some(Toggled::True));
        h.state_mut().move_track_fader(id, -3.0, true);

        let session = h.state().engine.session();
        assert_eq!(session.edit.selected_tracks, selected);
        assert_eq!(session.track_by_name("Lead").unwrap().mixer.volume_db, -3.0);
        assert_eq!(session.track_by_name("Double").unwrap().mixer.volume_db, -9.0);
        assert_eq!(session.track_by_name("Keys").unwrap().mixer.volume_db, 0.0);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod shared_link_tests;
