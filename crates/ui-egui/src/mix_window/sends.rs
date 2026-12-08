use super::plugin_menu::MenuSearch;
use super::routing::{destination_meter, paint_route_color, route_menu_row, route_name};
use super::slots::{COMPACT_SLOT, Mark, SendSlotFace, empty_slot, level_icon, used_slot};
use super::{
    Align2, ChannelFormat, Rect, Route, Sense, SoundApp, Stroke, StrokeKind, Tokens, Track, TrackId, TrackKind, Ui, db_text, json, pan_knob,
    pan_text, pos2, regular, text_toggle, vec2,
};
use crate::widgets::{SelectorLabels, fader, selector_box_named};

/// Draw one send slot: the route area picks a destination, while the level area opens or edits the send level.
pub(crate) fn send_slot(app: &mut SoundApp, ui: &mut Ui, track: &Track, slot: usize, r: Rect) {
    let t = Tokens::current();
    let id = track.id;
    let current = track.mixer.sends.get(slot).and_then(Option::as_ref).map(|send| (send, route_name(app, &send.target)));
    let compact = r.width() < COMPACT_SLOT;
    // As in Pro Tools, only the fader icon opens a send's level; the rest of the slot picks its
    // destination. A short track's square has no icon, so all of it is the level.
    let level_r = if compact { r } else { level_icon(r).expand2(vec2(3.0, 0.0)).with_min_y(r.min.y).with_max_y(r.max.y) };
    let route_r = Rect::from_min_max(r.min, pos2((level_r.min.x - 1.0).max(r.min.x), r.max.y));
    let dsp_denied = app.meter_snapshot.tracks.get(&id).is_some_and(|meter| meter.tracking_dsp_routes.sends[slot]);
    let dsp_reason = crate::localization::text("DSP capacity unavailable. Assignment deactivated.");
    let route_resp = ui.interact(if current.is_some() { route_r } else { r }, ui.scope_id().with(("snd-route", id.0, slot)), Sense::click());
    route_resp.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::Role::Button, true, crate::localized_format!("Send {} for {}", (b'A' + slot as u8) as char, track.name));
        info.current_text_value = current.as_ref().map(|(_, name)| if dsp_denied { format!("{name} · {dsp_reason}") } else { name.clone() });
        info
    });
    let mark = if compact { Mark::Arrow } else { Mark::Letter((b'a' + slot as u8) as char) };
    match &current {
        Some((s, name)) => {
            let active = send_is_active(app, id, slot) && !dsp_denied;
            let displayed_db = app.displayed_send_level(id, slot, s.level_db);
            let level = soundcraft_model::fader_db_to_pos(displayed_db);
            let color = if dsp_denied {
                t.mute
            } else if !active {
                t.text_dim
            } else if s.mute {
                t.mute
            } else {
                t.text
            };
            let faces = if active { t.slot_face } else { t.slot_bypassed };
            let visible = if dsp_denied { std::borrow::Cow::Owned(format!("DSP! {name}")) } else { std::borrow::Cow::Borrowed(name.as_str()) };
            used_slot(ui.painter(), r, faces, mark, &visible, color, Some(SendSlotFace { level, pre_fader: s.pre_fader, active }));
            paint_route_color(app, ui, r, &s.target);
            if app.ui.show_send_assignment_meter {
                assignment_meter(app, ui, track, slot, r);
            }
            let mode = if dsp_denied {
                dsp_reason
            } else {
                crate::localization::text(if !active {
                    "Inactive"
                } else if s.pre_fader {
                    "Pre-fader"
                } else {
                    "Post-fader"
                })
            };
            if dsp_denied {
                let _ = route_resp.clone().on_hover_text(format!("{name} · {dsp_reason}"));
            }
            route_resp.ctx.accesskit_node_builder(route_resp.id, |node| node.set_description(mode));
            let which = (b'A' + slot as u8) as char;
            let shown = app.ui.send_windows.contains(&(id, slot));
            let level_resp = ui.interact(level_r, ui.scope_id().with(("send-value", id.0, slot)), Sense::click_and_drag());
            level_resp.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    true,
                    crate::localized_format!("Send {which} level for {track}", which = which, track = track.name),
                )
            });
            let fader_mode = if app.send_fader_uses_trim(id) { crate::localization::text("Relative trim offset") } else { mode };
            level_resp.ctx.accesskit_node_builder(level_resp.id, |node| node.set_description(fader_mode));
            if shown {
                ui.painter().rect_stroke(level_r.shrink(0.5), 1.0, Stroke::new(1.5, t.accent), StrokeKind::Inside);
            }
            if level_resp.clicked() {
                if ui.input(|i| i.modifiers.alt) {
                    app.move_send_fader(id, slot, 0.0, false);
                } else if shown {
                    app.ui.send_windows.retain(|&target| target != (id, slot));
                } else {
                    open_send_window(app, id, slot);
                }
            }
            if level_resp.dragged() {
                // Use this frame's pointer movement. `Response::drag_delta()` is cumulative, so
                // applying it to the already-updated value made trackpad adjustment accelerate.
                // Ctrl (Command on a Mac) gives fine control, as on a fader, and so does Shift.
                let (dy, fine) = ui.input(|i| (i.pointer.delta().y, i.modifiers.shift || i.modifiers.command || i.modifiers.ctrl));
                let db = dragged_send_db(displayed_db, dy, fine);
                app.move_send_fader(id, slot, db, true);
            }
            let fine_drag = if ui.ctx().os().is_mac() { "⌘-drag" } else { "Ctrl-drag" };
            let tip = crate::localized_format!(
                "Send {which} to {name}: {db} dB\nClick for the send fader · drag vertically to adjust · {fine_drag} or Shift-drag for fine control · Alt-click for 0 dB · right-click for options",
                which = which,
                name = name,
                db = db_text(displayed_db),
                fine_drag = fine_drag
            );
            let _ = level_resp.clone().on_hover_text(format!("{tip}\n{fader_mode}"));
            level_resp.context_menu(|ui| send_options_menu(app, ui, id, slot, s));
        }
        None => empty_slot(ui.painter(), r, ui.rect_contains_pointer(r), mark),
    }
    send_route_menu(app, ui, &route_resp, id, slot, current);
}

fn assignment_meter(app: &SoundApp, ui: &mut Ui, track: &Track, slot: usize, face: Rect) {
    let peak = app
        .meter_snapshot
        .tracks
        .get(&track.id)
        .filter(|_| app.meters_live())
        .and_then(|meter| meter.send_peaks.get(slot))
        .copied()
        .unwrap_or_default();
    let rect = Rect::from_min_max(pos2(face.left() + 3.0, face.bottom() - 3.0), pos2(face.right() - 3.0, face.bottom() - 1.0));
    if !rect.is_positive() {
        return;
    }
    let tokens = Tokens::current();
    ui.painter().rect_filled(rect, 0.5, tokens.button_border);
    let width = rect.width() * crate::widgets::level_pos(peak);
    ui.painter().rect_filled(rect.with_max_x(rect.left() + width), 0.5, tokens.meter_green);
    let response = ui.interact(rect, ui.scope_id().with(("send_assignment_meter", track.id, slot)), Sense::hover());
    let letter = char::from(b'A' + slot as u8);
    let name = crate::localized_format!("Send {} assignment meter for {}", letter, track.name);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Meter, true, &name);
        info.current_text_value = Some(crate::localized_format!("{} dBFS", db_text(soundcraft_dsp::gain_to_db(peak))));
        info
    });
}

fn send_is_active(app: &SoundApp, track: TrackId, slot: usize) -> bool {
    !app.engine.session().edit.flag(&soundcraft_model::inactive_send_flag(track, slot))
}

/// Open the Send controls for a track and slot, keeping every other send window open.
pub(crate) fn open_send_window(app: &mut SoundApp, track: TrackId, slot: usize) {
    if !app.ui.send_windows.contains(&(track, slot)) {
        app.ui.send_windows.push((track, slot));
    }
}

pub(crate) fn send_window_id(document: u64, track: TrackId, slot: usize) -> egui::Id {
    egui::Id::unique(("send_window", document, track, slot))
}

pub(super) fn send_windows(app: &mut SoundApp, ctx: &egui::Context) {
    for (index, (track, slot)) in app.ui.send_windows.clone().into_iter().enumerate() {
        if !send_window_contents(app, ctx, track, slot, index) {
            app.ui.send_windows.retain(|&target| target != (track, slot));
        }
    }
}

/// Returns false when this window closes or its send disappears.
fn send_window_contents(app: &mut SoundApp, ctx: &egui::Context, id: TrackId, slot: usize, index: usize) -> bool {
    let Some((name, send)) = app.engine.session().track(id).and_then(|t| Some((t.name.clone(), t.mixer.sends.get(slot).cloned().flatten()?))) else {
        return false;
    };
    let t = Tokens::current();
    let mut open = true;
    let letter = char::from(b'A' + slot as u8);
    egui::Window::new(crate::localized_format!("{name} · Send {letter}", name = name, letter = letter))
        .id(send_window_id(app.doc_epoch, id, slot))
        .open(&mut open)
        .auto_sized()
        .collapsible(false)
        .default_pos(super::default_route_window_position(ctx, index + app.ui.output_windows.len()))
        .show(ctx, |ui| {
            ui.set_width(150.0);
            ui.vertical_centered(|ui| {
                let route = route_name(app, &send.target);
                let label = crate::localized_format!("Send {} destination for {}", letter, name);
                let destination = ui
                    .push_id(("send_destination", app.doc_epoch, id.0, slot), |ui| {
                        let width = ui.available_width();
                        selector_box_named(ui, width, 18.0, &route, t.counter_text, SelectorLabels { name: &label, value: &route, tooltip: &label })
                    })
                    .inner;
                paint_route_color(app, ui, destination.rect, &send.target);
                send_route_menu(app, ui, &destination, id, slot, Some((&send, route)));
                let meter_label = crate::localized_format!("Send {} destination meter for {}", letter, name);
                destination_meter(app, ui, &send.target, &meter_label);
                let mut active = send_is_active(app, id, slot);
                let active_label = crate::localized_format!("Send {} active for {}", letter, name);
                let active_toggle = crate::widgets::checkbox(ui, &mut active, crate::localization::text("Active"));
                if active_toggle.accessible_name(active_label).changed() {
                    let _ = app.run("mix.send_active", json!({"track": id, "slot": slot, "active": active}));
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(((ui.available_width() - 62.0) / 2.0).max(0.0));
                    let pre_label = crate::localized_format!("Pre-fader Send {} for {}", letter, name);
                    if text_toggle(ui, vec2(36.0, 18.0), "PRE", send.pre_fader, t.accent, &pre_label).clicked() {
                        let _ = app.run("mix.send_level", json!({"track": id.0, "slot": slot, "pre_fader": !send.pre_fader}));
                    }
                    let mute_label = crate::localized_format!("Mute Send {} for {}", letter, name);
                    if text_toggle(ui, vec2(22.0, 18.0), "M", send.mute, t.mute, &mute_label).clicked() {
                        let _ = app.run("mix.send_level", json!({"track": id.0, "slot": slot, "mute": !send.mute}));
                    }
                });
                if !follow_main_pan_toggle(app, ui, id, slot, &send) {
                    let mut pan = send.pan;
                    let pan_label = crate::localized_format!("Send {} pan for {} (drag; double-click centres)", letter, name);
                    let pan_control = pan_knob(ui, 32.0, &mut pan, &pan_label);
                    if pan_control.dragged() && !app.latch_pointer_released(id) {
                        app.remember_latched_send_pan(id, slot);
                        app.gesture = Some(crate::Gesture::SendPan { track: id, slot });
                    }
                    if (pan - send.pan).abs() > f32::EPSILON && !app.latch_pointer_released(id) {
                        let _ = app.engine.execute_merged(
                            "mix.send_level",
                            &json!({"track": id.0, "slot": slot, "pan": pan}),
                            &format!("send-pan:{}:{slot}", id.0),
                        );
                        app.remember_stopped_latch_gesture();
                    }
                    ui.label(egui::RichText::new(pan_text(send.pan)).color(t.counter_text).small());
                }
                let (fr, fresp) = ui.allocate_exact_size(vec2(56.0, 220.0), Sense::hover());
                fresp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Slider, true, crate::localized_format!("Send {} level control for {}", letter, name))
                });
                let level_label = if app.send_fader_uses_trim(id) {
                    crate::localized_format!("Send {} trim for {}", letter, name)
                } else {
                    crate::localized_format!("Send {} fader for {}", letter, name)
                };
                let displayed_db = app.displayed_send_level(id, slot, send.level_db);
                if let Some(db) = fader(ui, fr, displayed_db, ui.scope_id().with("send_fader"), &level_label) {
                    app.move_send_fader(id, slot, db, true);
                }
                let (rr, _) = ui.allocate_exact_size(vec2(64.0, 15.0), Sense::hover());
                ui.painter().rect_filled(rr, 1.0, t.counter_bg);
                let shown = db_text(displayed_db);
                let (_, typed) = editable_readout(
                    ui,
                    rr,
                    ui.scope_id().with("send_level_value"),
                    Readout {
                        name: &crate::localized_format!("Send {} level value for {}", letter, name),
                        display: &shown,
                        edit_initial: &format!("{displayed_db:.1}"),
                        parse: parse_db,
                        reset: 0.0,
                    },
                );
                if let Some(db) = typed {
                    app.move_send_fader(id, slot, db, false);
                }
            });
        });
    open
}

fn follow_main_pan_toggle(app: &mut SoundApp, ui: &mut Ui, track: TrackId, slot: usize, send: &soundcraft_model::SendSlot) -> bool {
    let session = app.engine.session();
    let format = match &send.target {
        Route::Bus(bus) => session.bus(*bus).map(|bus| bus.format),
        Route::Hardware(name) => session.outputs.iter().find(|output| output.name == *name).map(|output| output.format),
        _ => None,
    };
    if format != Some(ChannelFormat::Stereo) || session.track(track).is_none_or(|track| track.channels() > 2) {
        return false;
    }
    let mut linked = session.edit.flag(&soundcraft_model::stereo_send_pan_link_flag(track, slot));
    if crate::widgets::checkbox(ui, &mut linked, crate::localization::text("Follow Main Pan")).changed() {
        let _ = app.run("mix.send_level", json!({"track": track, "slot": slot, "follow_main_pan": linked}));
    }
    linked
}

/// Secondary controls live behind the amount readout, separate from the bus selector like Logic.
fn send_options_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId, slot: usize, send: &soundcraft_model::SendSlot) {
    ui.set_min_width(230.0);
    ui.strong(crate::localized_format!("Send {} · {}", (b'A' + slot as u8) as char, route_name(app, &send.target)));
    let displayed_db = app.displayed_send_level(id, slot, send.level_db);
    let mut db = f64::from(displayed_db.max(-60.0));
    let slider = crate::widgets::FineSlider::new(&mut db, -60.0..=12.0).text(crate::localization::text("Level")).suffix(" dB").show(ui);
    if slider.changed() {
        app.move_send_fader(id, slot, db as f32, slider.dragged());
    }
    send_level_scale(ui, displayed_db);
    ui.horizontal(|ui| {
        for (label, delta) in [("−3", -3.0), ("−1", -1.0), ("+1", 1.0), ("+3", 3.0)] {
            if ui.small_button(label).clicked() {
                let db = (displayed_db.max(-60.0) + delta).clamp(-60.0, 12.0);
                app.move_send_fader(id, slot, db, false);
            }
        }
        if ui.small_button(crate::localization::text("0 dB")).clicked() {
            app.move_send_fader(id, slot, 0.0, false);
        }
        if ui.small_button(crate::localization::text("−∞")).clicked() {
            app.move_send_fader(id, slot, -144.0, false);
        }
    });
    if !follow_main_pan_toggle(app, ui, id, slot, send) {
        let mut pan = f64::from(send.pan);
        let pan_control = crate::widgets::FineSlider::new(&mut pan, -1.0..=1.0).text(crate::localization::text("Pan")).show(ui);
        if pan_control.dragged() && !app.latch_pointer_released(id) {
            app.remember_latched_send_pan(id, slot);
            app.gesture = Some(crate::Gesture::SendPan { track: id, slot });
        }
        if pan_control.changed() && !app.latch_pointer_released(id) {
            let _ =
                app.engine.execute_merged("mix.send_level", &json!({"track": id.0, "slot": slot, "pan": pan}), &format!("send-pan:{}:{slot}", id.0));
            app.remember_stopped_latch_gesture();
        }
    }
    ui.horizontal(|ui| {
        let mut mute = send.mute;
        if crate::widgets::checkbox(ui, &mut mute, crate::localization::text("Mute")).changed() {
            let _ = app.run("mix.send_level", json!({"track": id.0, "slot": slot, "mute": mute}));
        }
        let mut pre = send.pre_fader;
        if crate::widgets::checkbox(ui, &mut pre, crate::localization::text("Pre-fader")).changed() {
            let _ = app.run("mix.send_level", json!({"track": id.0, "slot": slot, "pre_fader": pre}));
        }
    });
    if let Route::Bus(bus) = send.target
        && let Some(aux) =
            app.engine.session().tracks.iter().find(|t| t.kind == TrackKind::Aux && t.mixer.input == Route::Bus(bus)).map(|t| (t.id, t.name.clone()))
        && ui.button(crate::localization::text("Rename bus…")).clicked()
    {
        app.dialogs.open_rename_track(aux.0, &aux.1);
        ui.close();
    }
}

/// A send level after a vertical drag of `dy` points: along the fader's taper, like the level bar,
/// so it runs smoothly down to −∞ and back. About 0.15 dB a point near 0 dB (0.02 when fine).
pub(super) fn dragged_send_db(db: f32, dy: f32, fine: bool) -> f32 {
    let per_point = if fine { 0.0004 } else { 0.003 };
    soundcraft_model::fader_pos_to_db(soundcraft_model::fader_db_to_pos(db) - dy * per_point)
}

/// What an [`editable_readout`] shows and how a typed value is parsed.
pub(crate) struct Readout<'a> {
    /// Accessible name of the text field shown while editing.
    pub(crate) name: &'a str,
    /// The value painted while not editing.
    pub(crate) display: &'a str,
    /// The editor's initial text.
    pub(crate) edit_initial: &'a str,
    pub(crate) parse: fn(&str) -> Option<f32>,
    /// The value an Alt-click sets.
    pub(crate) reset: f32,
}

/// Paint a value until clicked, then replace it with a focused text field. Enter or clicking away
/// commits a valid value; Escape cancels, and so does the field losing focus while hidden.
/// Alt-click returns `reset`. The interaction response remains available for dragging.
pub(crate) fn editable_readout(ui: &mut Ui, r: Rect, id: egui::Id, readout: Readout<'_>) -> (Option<egui::Response>, Option<f32>) {
    let Readout { name, display, edit_initial, parse, reset } = readout;
    let t = Tokens::current();
    let active_id = id.with("active");
    let text_id = id.with("text");
    let mut active: bool = ui.data(|d| d.get_temp(active_id)).unwrap_or(false);
    let mut started = false;
    let mut response = None;
    let mut value = None;
    if !active {
        let resp = ui.interact(r, id, Sense::click_and_drag());
        let alt = ui.input(|i| i.modifiers.alt);
        if resp.clicked() && alt {
            value = Some(reset);
        }
        if resp.clicked() && !alt && !resp.double_clicked() {
            active = true;
            started = true;
            ui.data_mut(|d| d.insert_temp(text_id, edit_initial.to_string()));
        } else {
            ui.painter().with_clip_rect(r).text(r.center(), Align2::CENTER_CENTER, display, regular(9.0), t.counter_text);
        }
        response = Some(resp);
    }
    if active {
        let mut text: String = ui.data(|d| d.get_temp(text_id)).unwrap_or_else(|| edit_initial.to_string());
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(r));
        child.visuals_mut().override_text_color = Some(t.counter_text);
        let edit = egui::TextEdit::singleline(&mut text)
            .id(id.with("editor"))
            .frame(egui::Frame::NONE)
            .align(egui::Align2::CENTER_TOP)
            .font(regular(9.0))
            .desired_width(r.width());
        let edit_resp = crate::widgets::named_text_field(child.add_sized(r.size(), edit), name);
        if started {
            edit_resp.request_focus();
        }
        let (enter, escape) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if escape {
            active = false;
        } else if (enter && edit_resp.has_focus()) || edit_resp.lost_focus() {
            if let Some(parsed) = parse(&text) {
                value = Some(parsed);
                active = false;
            } else if edit_resp.lost_focus() {
                active = false;
            }
        } else if !started && !edit_resp.has_focus() {
            active = false;
        }
        ui.data_mut(|d| d.insert_temp(text_id, text));
    }
    ui.data_mut(|d| d.insert_temp(active_id, active));
    (response, value)
}

pub(crate) fn parse_db(text: &str) -> Option<f32> {
    let cleaned = text.trim().to_ascii_lowercase().replace("db", "").replace(',', ".");
    if matches!(cleaned.trim(), "-inf" | "-infinity" | "off") {
        return Some(-144.0);
    }
    cleaned.trim().parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(-144.0, 12.0))
}

pub(crate) fn parse_pan(text: &str) -> Option<f32> {
    let cleaned = text.trim().to_ascii_lowercase().replace(',', ".");
    let (sign, number) = if let Some(v) = cleaned.strip_prefix('<').or_else(|| cleaned.strip_prefix('l')) {
        (-1.0, v)
    } else if let Some(v) = cleaned.strip_suffix('>').or_else(|| cleaned.strip_prefix('r')) {
        (1.0, v)
    } else {
        (1.0, cleaned.as_str())
    };
    let raw = number.trim().parse::<f32>().ok()? * sign;
    let value = if number.contains('.') && raw.abs() <= 1.0 { raw } else { raw / 100.0 };
    value.is_finite().then_some(value.clamp(-1.0, 1.0))
}

/// A compact calibrated scale for a send. The marks use the same taper as the strip's level bar.
fn send_level_scale(ui: &mut Ui, db: f32) {
    let t = Tokens::current();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
    let line_y = r.min.y + 4.0;
    ui.painter().line_segment([pos2(r.min.x, line_y), pos2(r.max.x, line_y)], Stroke::new(1.0, t.border));
    for (i, mark) in [-60.0f32, -24.0, -10.0, 0.0, 6.0, 12.0].into_iter().enumerate() {
        let x = r.min.x + r.width() * soundcraft_model::fader_db_to_pos(mark);
        ui.painter().line_segment([pos2(x, line_y - 3.0), pos2(x, line_y + 3.0)], Stroke::new(1.0, t.text_dim));
        let align = if i == 0 {
            Align2::LEFT_TOP
        } else if i == 5 {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let label = if mark > 0.0 { format!("+{mark:.0}") } else { format!("{mark:.0}") };
        ui.painter().text(pos2(x, line_y + 5.0), align, label, regular(8.0), t.text_dim);
    }
    let x = r.min.x + r.width() * soundcraft_model::fader_db_to_pos(db);
    ui.painter().line_segment([pos2(x, r.min.y), pos2(x, line_y + 3.0)], Stroke::new(2.0, t.counter_text));
}

/// Preferred height when the header and actions leave room for a longer destination list.
const SEND_MENU_HEIGHT: f32 = 330.0;

/// A menu under `field` that opens and closes on its clicks and closes on a click outside it: `header` stays at the
/// top, `total_rows` rows of `row_height` scroll under it (only the rows in view are laid out) and `footer` stays under
/// the list. The menu is up to [`SEND_MENU_HEIGHT`] tall and the room on its side of the field, at least as wide as
/// the field, and opens below the field or above it, never beside it. Returns what `rows` and `footer` returned, or
/// `None` while the menu is closed.
fn header_footer_menu<H, R, F>(
    ui: &Ui,
    field: &egui::Response,
    header: impl FnOnce(&mut Ui) -> H,
    row_height: f32,
    total_rows: impl FnOnce(&H) -> usize,
    rows: impl FnOnce(&mut Ui, std::ops::Range<usize>, H) -> R,
    footer: impl FnOnce(&mut Ui) -> F,
) -> Option<(R, F)> {
    let screen = ui.ctx().content_rect();
    let room = (screen.bottom() - field.rect.bottom()).max(field.rect.top() - screen.top());
    let frame = egui::Frame::popup(ui.style()).total_margin().sum().y;
    let height = (room - frame).max(0.0);
    let flipped: &'static [egui::RectAlign] =
        if ui.ctx().global_style().right_to_left { &[egui::RectAlign::TOP_END] } else { &[egui::RectAlign::TOP_START] };
    let popup = egui::Popup::menu(field);
    let id = popup.get_id();
    let footer_id = id.with("footer-height");
    let shown = popup
        .align_alternatives(flipped)
        .max_height_from_constrain(true)
        .width(field.rect.width())
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(ui.available_width());
            let space = height.min(ui.available_height());
            let header_top = ui.cursor().top();
            let header = header(ui);
            let header_height = ui.cursor().top() - header_top;
            let previous_footer = ui.data(|d| d.get_temp::<f32>(footer_id)).unwrap_or(0.0);
            let footer_room = previous_footer + ui.spacing().item_spacing.y;
            // Only the destination list shrinks. Footer buttons keep distinct hit areas even
            // when a populated send exposes more actions than the preferred height can fit.
            let total = total_rows(&header);
            let preferred_list = (SEND_MENU_HEIGHT - header_height - footer_room).max(row_height * total.min(3) as f32);
            let list_room = preferred_list.min((space - header_height - footer_room).max(0.0));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let list = egui::ScrollArea::vertical().max_height(list_room).show_rows(ui, row_height, total, |ui, range| rows(ui, range, header)).inner;
            let top = ui.cursor().top();
            let remaining = (space - (top - header_top)).max(row_height);
            let (footer, footer_height) = if previous_footer > remaining {
                let scrolling = egui::ScrollArea::vertical().id_salt("send-actions").max_height(remaining).show(ui, footer);
                (scrolling.inner, scrolling.content_size.y)
            } else {
                let selected = footer(ui);
                (selected, ui.min_rect().bottom() - top)
            };
            ui.data_mut(|d| d.insert_temp(footer_id, footer_height));
            if (footer_height - previous_footer).abs() > 0.5 {
                ui.ctx().request_repaint();
            }
            (list, footer)
        })
        .map(|shown| shown.inner);
    if shown.is_some() {
        ui.ctx().accesskit_node_builder(id, |node| node.set_role(egui::accesskit::Role::ListBox));
    }
    shown
}

/// What the send menu's footer was used for.
enum SendFooter {
    /// A new bus in this format (`mono` or `stereo`), with the send going to it.
    NewBus(&'static str),
    NewAuxReturn,
    RecallPreset,
    ExistingAux(TrackId),
    HardwareOutput(String),
    RemoveSend,
    SetPreFader(bool),
    SetActive(bool),
    ShowBusUsers(soundcraft_model::BusId),
    Transfer {
        copy: bool,
        track: TrackId,
        slot: usize,
    },
}

fn send_transfer_menu(ui: &mut Ui, app: &SoundApp, label: &str, copy: bool) -> Option<SendFooter> {
    let mut picked = None;
    ui.menu_button(crate::localization::text(label), |ui| {
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            for track in &app.engine.session().tracks {
                let slots: Vec<_> =
                    (0..soundcraft_model::SEND_SLOTS).filter(|&slot| soundcraft_model::send_transfer_destination_available(track, slot)).collect();
                if slots.is_empty() {
                    continue;
                }
                ui.push_id(track.id.0, |ui| {
                    ui.menu_button(&track.name, |ui| {
                        for slot in slots {
                            if ui.button(crate::localized_format!("Send {}", (b'A' + slot as u8) as char)).clicked() {
                                picked = Some(SendFooter::Transfer { copy, track: track.id, slot });
                                egui::Popup::close_all(ui.ctx());
                            }
                        }
                    });
                });
            }
        });
    });
    picked
}

/// The send's destination menu: a title and the bus search on top, the matching buses in a list
/// that scrolls, "new mono bus" / "new stereo bus" (and "Remove send" for an existing send) fixed under it.
/// `current` is the send's destination and its name, if the slot has a send.
fn send_route_menu(
    app: &mut SoundApp,
    ui: &Ui,
    field: &egui::Response,
    id: TrackId,
    slot: usize,
    current: Option<(&soundcraft_model::SendSlot, String)>,
) {
    let which = (b'A' + slot as u8) as char;
    let has_send = current.is_some();
    let header = |ui: &mut Ui| {
        ui.set_min_width(250.0);
        match &current {
            Some((_, name)) => {
                ui.horizontal(|ui| {
                    ui.strong(crate::localized_format!("Send {which}", which = which));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(name).color(Tokens::current().counter_text));
                    });
                });
                ui.label(egui::RichText::new(crate::localization::text("DESTINATION")).size(8.0).color(Tokens::current().text_dim));
            }
            None => {
                ui.strong(crate::localized_format!("Send {which} · Choose destination", which = which));
            }
        }
        let search = MenuSearch::show(ui, field.id.with(("send-bus-search", id.0, slot)), crate::localization::text("Search buses…"));
        let busses = &app.engine.session().busses;
        let visible: Vec<_> = busses.iter().filter(|bus| search.matches(&bus.name)).collect();
        (search, visible)
    };
    let target = current.as_ref().map(|(send, _)| &send.target);
    let row_h = ui.spacing().interact_size.y;
    let shown = header_footer_menu(
        ui,
        field,
        header,
        row_h,
        |(_, visible)| visible.len(),
        |ui, range, (search, visible)| {
            let n = visible.len();
            let picked = search.list_rows(ui, range, n, |ui, i, highlighted| {
                let is_current = matches!(target, Some(Route::Bus(bus_id)) if *bus_id == visible[i].id);
                let color = soundcraft_model::route_color::for_route(app.engine.session(), &Route::Bus(visible[i].id));
                route_menu_row(ui, highlighted || (is_current && !search.typing()), &visible[i].name, &visible[i].name, color)
            });
            picked.map(|i| {
                ui.close();
                visible[i].name.clone()
            })
        },
        |ui| {
            if ui.button(crate::localization::text("Recall Sends from Track Preset…")).clicked() {
                ui.close();
                return Some(SendFooter::RecallPreset);
            }
            for (label, format) in [(crate::localization::text("new mono bus"), "mono"), (crate::localization::text("new stereo bus"), "stereo")] {
                if ui.button(label).clicked() {
                    ui.close();
                    return Some(SendFooter::NewBus(format));
                }
            }
            if ui.button(crate::localization::text("Create Aux Return…")).clicked() {
                ui.close();
                return Some(SendFooter::NewAuxReturn);
            }
            let session = app.engine.session();
            if !session.outputs.is_empty() {
                let mut picked = None;
                ui.menu_button(crate::localization::text("Hardware Outputs"), |ui| {
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for output in &session.outputs {
                            if ui.button(&output.name).clicked() {
                                picked = Some(SendFooter::HardwareOutput(output.name.clone()));
                                egui::Popup::close_all(ui.ctx());
                            }
                        }
                    });
                });
                if picked.is_some() {
                    return picked;
                }
            }
            let mut returns = session.tracks.iter().filter(|track| soundcraft_model::send_aux_destination_available(session, id, track)).peekable();
            if returns.peek().is_some() {
                let mut picked = None;
                ui.menu_button(crate::localization::text("Send to Existing Aux…"), |ui| {
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for track in returns {
                            if ui.button(crate::localized_format!("Send to {}", track.name)).clicked() {
                                picked = Some(SendFooter::ExistingAux(track.id));
                                egui::Popup::close_all(ui.ctx());
                            }
                        }
                    });
                });
                if picked.is_some() {
                    return picked;
                }
            }
            if let Some(Route::Bus(bus)) = target
                && let Some(bus) = app.engine.session().bus(*bus)
            {
                if ui.button(crate::localized_format!("Show tracks using {}", bus.name)).clicked() {
                    ui.close();
                    return Some(SendFooter::ShowBusUsers(bus.id));
                }
            }
            if matches!(target, Some(Route::Bus(_) | Route::Hardware(_))) {
                for (label, copy) in [("Move send to…", false), ("Copy send to…", true)] {
                    if let Some(action) = send_transfer_menu(ui, app, label, copy) {
                        return Some(action);
                    }
                }
            }
            if let Some((send, _)) = &current {
                let active = send_is_active(app, id, slot);
                let activation = if active { "Deactivate Send" } else { "Activate Send" };
                if ui.button(crate::localization::text(activation)).clicked() {
                    ui.close();
                    return Some(SendFooter::SetActive(!active));
                }
                let label = if send.pre_fader { "Set Post-fader" } else { "Set Pre-fader" };
                if ui.button(crate::localization::text(label)).clicked() {
                    ui.close();
                    return Some(SendFooter::SetPreFader(!send.pre_fader));
                }
            }
            if has_send && ui.button(crate::localization::text("Remove send")).clicked() {
                ui.close();
                return Some(SendFooter::RemoveSend);
            }
            None
        },
    );
    let Some((picked, footer)) = shown else { return };
    // Open the fader of a new send. Reassigning a destination leaves its window state alone.
    let show_new_send = |app: &mut SoundApp| {
        if !has_send {
            open_send_window(app, id, slot);
        }
    };
    // A new send starts at the Sends Default to preference; re-targeting keeps the send's level.
    let send_params = |app: &SoundApp, bus: &str| {
        let mut p = json!({"track": id.0, "slot": slot, "bus": bus});
        if !has_send {
            p["level_db"] = json!(app.ui.sends_default.level_db());
        }
        p
    };
    if let Some(bus) = picked
        && app.run("mix.send", send_params(app, &bus)).is_ok()
    {
        show_new_send(app);
    }
    match footer {
        Some(SendFooter::NewBus(format)) => {
            let busses = &app.engine.session().busses;
            let mut n = busses.len() + 1;
            while busses.iter().any(|bus| bus.name.eq_ignore_ascii_case(&format!("Bus {n}")))
                || app.engine.session().track_by_name(&format!("Bus {n}")).is_some()
            {
                n += 1;
            }
            if app.run("mix.new_bus", json!({"name": format!("Bus {n}"), "format": format})).is_ok()
                && app.run("mix.send", send_params(app, &format!("Bus {n}"))).is_ok()
            {
                show_new_send(app);
            }
        }
        Some(SendFooter::RecallPreset) => app.dialogs.open_recall_preset_sends(id),
        Some(SendFooter::NewAuxReturn) => {
            if let Some(track) = app.engine.session().track(id) {
                let name = crate::localized_format!("{} Send {}", track.name, which);
                app.dialogs.set(crate::dialogs::Dialog::CreateSendReturn { track: id, slot, name, mono: false });
            }
        }
        Some(SendFooter::ExistingAux(aux)) => {
            let mut params = json!({"track": id, "slot": slot, "aux": aux});
            if !has_send {
                params["level_db"] = json!(app.ui.sends_default.level_db());
            }
            if app.run("mix.send_to_aux", params).is_ok() {
                show_new_send(app);
            }
        }
        Some(SendFooter::HardwareOutput(output)) => {
            let mut params = json!({"track": id, "slot": slot, "output": output});
            if !has_send {
                params["level_db"] = json!(app.ui.sends_default.level_db());
            }
            if app.run("mix.send", params).is_ok() {
                show_new_send(app);
            }
        }
        Some(SendFooter::Transfer { copy, track, slot: destination }) => {
            let command = if copy { "mix.send_copy" } else { "mix.send_move" };
            if app.run(command, json!({"track": id.0, "slot": slot, "to_track": track.0, "to_slot": destination})).is_ok()
                && !copy
                && app.ui.send_windows.contains(&(id, slot))
            {
                app.ui.send_windows.retain(|&target| target != (id, slot));
                open_send_window(app, track, destination);
            }
        }
        Some(SendFooter::ShowBusUsers(bus)) => {
            let _ = app.run("view.bus_users", json!({"bus": bus.0}));
        }
        Some(SendFooter::SetActive(active)) => {
            let _ = app.run("mix.send_active", json!({"track": id, "slot": slot, "active": active}));
        }
        Some(SendFooter::SetPreFader(pre_fader)) => {
            let _ = app.run("mix.send_level", json!({"track": id.0, "slot": slot, "pre_fader": pre_fader}));
        }
        Some(SendFooter::RemoveSend) => {
            let _ = app.run("mix.send_remove", json!({"track": id.0, "slot": slot}));
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use crate::preferences::SendsDefault;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_model::ChannelFormat;

    /// Filtering the destination list to nothing shrinks the menu; clearing the filter grows it
    /// back, with the search field in the same place and the footer under the list.
    #[test]
    fn the_send_destination_menu_grows_back_when_the_search_is_cleared() {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        for n in 0..30 {
            app.run("mix.new_bus", json!({"name": format!("Aux {n}")})).unwrap();
        }
        let kick = app.engine.session().track_by_name("Kick").unwrap().id;
        app.run("mix.send", json!({"track": kick.0, "slot": 0, "bus": "Aux 0"})).unwrap();
        let _palette = crate::theme::lock_test_palette();
        let mut ready = false;
        let mut h = Harness::builder().with_size(vec2(600.0, 800.0)).build_ui_state(
            move |ui, (app, kick): &mut (SoundApp, TrackId)| {
                if !ready {
                    crate::fonts::install(ui.ctx(), true);
                    crate::theme::apply(ui.ctx(), false);
                    ready = true;
                    return;
                }
                let track = app.engine.session().track(*kick).cloned().unwrap();
                let r = Rect::from_min_size(ui.max_rect().min + vec2(20.0, 20.0), vec2(120.0, 24.0));
                send_slot(app, ui, &track, 0, r);
            },
            (app, kick),
        );
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        let field = |h: &Harness<'_, (SoundApp, TrackId)>| h.get_by_role(egui::accesskit::Role::TextInput).rect();
        let footer = |h: &Harness<'_, (SoundApp, TrackId)>| h.get_by_label("Remove send").rect();
        let (search, full) = (field(&h), footer(&h));
        let first_destination = h.get_by_label("Verb").rect();
        assert!(h.query_by_label("new stereo bus").is_some(), "the footer offers a new stereo bus");
        assert!(first_destination.top() >= search.bottom() && first_destination.bottom() <= full.top(), "the list sits under the search");

        h.get_by_role(egui::accesskit::Role::TextInput).type_text("zzzz");
        h.run();
        let none = footer(&h);
        assert!(h.query_by_label("Verb").is_none(), "a destination that does not match is filtered out");
        assert!(none.top() < full.top() - first_destination.height(), "no matches shrink the menu: {none:?} vs {full:?}");
        assert_eq!(field(&h), search, "the search field stays put");

        for _ in 0..4 {
            h.key_press(egui::Key::Backspace);
            h.run();
        }
        assert_eq!(field(&h), search, "the search field stays put");
        assert_eq!(h.get_by_label("Verb").rect(), first_destination, "the destination row returns to its original place");
        assert!((footer(&h).top() - full.top()).abs() < 1.0, "cleared, the footer is back under the full list: {:?} vs {full:?}", footer(&h));
    }

    /// Kick's send A slot in a test harness, with buses "Aux" and "Other"; with `existing_send`, the
    /// slot already sends to "Other".
    fn kick_send_harness(existing_send: bool) -> (Harness<'static, (SoundApp, TrackId)>, TrackId) {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        app.run("mix.new_bus", json!({"name": "Aux"})).unwrap();
        app.run("mix.new_bus", json!({"name": "Other"})).unwrap();
        let kick = app.engine.session().track_by_name("Kick").unwrap().id;
        if existing_send {
            app.run("mix.send", json!({"track": kick.0, "slot": 0, "bus": "Other"})).unwrap();
        }
        let mut ready = false;
        let h = Harness::builder().with_size(vec2(600.0, 800.0)).build_ui_state(
            move |ui, (app, kick): &mut (SoundApp, TrackId)| {
                if !ready {
                    crate::fonts::install(ui.ctx(), true);
                    crate::theme::apply(ui.ctx(), false);
                    ready = true;
                    return;
                }
                let track = app.engine.session().track(*kick).cloned().unwrap();
                let (r, _) = ui.allocate_exact_size(vec2(120.0, 24.0), Sense::hover());
                send_slot(app, ui, &track, 0, r);
                send_windows(app, ui.ctx());
                crate::dialogs::show(app, ui.ctx());
            },
            (app, kick),
        );
        (h, kick)
    }

    /// Creating a send opens its Send window, so the new send's fader is on screen right away (#1269).
    #[test]
    fn creating_a_send_opens_its_send_window() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(false);
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        h.get_by_label("Aux").click();
        h.run();
        let (app, _) = h.state();
        let send = app.engine.session().track(kick).and_then(|t| t.mixer.sends.first().cloned().flatten());
        assert!(send.is_some(), "the send was created");
        assert_eq!(app.ui.send_windows, [(kick, 0)], "the new send's window is open");
    }

    #[test]
    fn the_send_chooser_creates_a_named_aux_return_and_opens_the_new_send() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(false);
        h.state_mut().0.ui.sends_default = SendsDefault::Unity;
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        h.get_by_label("Create Aux Return…").click();
        h.run();
        h.get_by_label("Mono").click();
        h.run();
        h.get_by_label("Create").click();
        h.run();

        let (app, _) = h.state();
        let s = app.engine.session();
        let aux = s.track_by_name("Kick Send A").unwrap();
        let bus = s.bus_by_name("Kick Send A").unwrap();
        let send = s.track(kick).unwrap().mixer.sends[0].as_ref().unwrap();
        assert_eq!(aux.kind, TrackKind::Aux);
        assert_eq!(aux.format, ChannelFormat::Mono);
        assert_eq!(aux.mixer.input, Route::Bus(bus.id));
        assert_eq!(send.target, Route::Bus(bus.id));
        assert_eq!(send.level_db, 0.0);
        assert_eq!(app.ui.send_windows, [(kick, 0)]);
    }

    #[test]
    fn the_send_chooser_can_pick_an_existing_aux_by_track_name() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(false);
        let app = &mut h.state_mut().0;
        app.run("track.new", json!({"kind": "aux", "name": "Cue Receiver"})).unwrap();
        app.run("track.input", json!({"track": "Cue Receiver", "input": "Other"})).unwrap();
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        h.get_by_label("Send to Existing Aux…").click();
        h.run();
        h.get_by_label("Send to Cue Receiver").click();
        h.run();

        let (app, _) = h.state();
        let s = app.engine.session();
        let route = &s.track_by_name("Cue Receiver").unwrap().mixer.input;
        assert_eq!(route, &Route::Bus(s.bus_by_name("Other").unwrap().id));
        assert_eq!(&s.track(kick).unwrap().mixer.sends[0].as_ref().unwrap().target, route);
    }

    /// So does a send made with "new stereo bus".
    #[test]
    fn a_send_to_a_new_bus_opens_its_send_window() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(false);
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        h.get_by_label("new stereo bus").click();
        h.run();
        let (app, _) = h.state();
        assert!(app.engine.session().track(kick).and_then(|t| t.mixer.sends.first().cloned().flatten()).is_some(), "the send was created");
        assert_eq!(app.ui.send_windows, [(kick, 0)], "the new send's window is open");
    }

    /// #1388: the send menu asks for mono or stereo, and the new bus has the format picked.
    #[test]
    fn a_new_bus_from_the_send_menu_is_mono_or_stereo_as_picked() {
        let _palette = crate::theme::lock_test_palette();
        for (label, format) in [("new mono bus", ChannelFormat::Mono), ("new stereo bus", ChannelFormat::Stereo)] {
            let (mut h, kick) = kick_send_harness(false);
            h.run();
            h.get_by_label("Send A for Kick").click();
            h.run();
            h.get_by_label(label).click();
            h.run();
            let (app, _) = h.state();
            let s = app.engine.session();
            let send = s.track(kick).and_then(|t| t.mixer.sends.first().cloned().flatten()).unwrap();
            let bus = s.busses.iter().find(|b| Route::Bus(b.id) == send.target).unwrap();
            assert_eq!(bus.format, format, "{label} makes a bus in that format");
        }
    }

    #[test]
    fn the_send_menu_toggles_activity_without_removing_the_assignment() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(true);
        h.run();
        let send = h.state().0.engine.session().track(kick).unwrap().mixer.sends[0].clone();
        for (action, expected) in [("Deactivate Send", "Inactive"), ("Activate Send", "Post-fader")] {
            h.get_by_label("Send A for Kick").click();
            h.run();
            h.get_by_label(action).click();
            h.run();
            let control = h.get_by_label("Send A for Kick");
            assert_eq!(control.accesskit_node().description().as_deref(), Some(expected));
            assert_eq!(control.value().as_deref(), Some("Other"));
            assert_eq!(h.state().0.engine.session().track(kick).unwrap().mixer.sends[0], send);
        }
    }

    #[test]
    fn collapsed_sends_show_and_change_pre_and_post_fader_modes() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("window.mix", json!({})).unwrap();
        let kick = TrackId(app.run("track.new", json!({"name": "Kick"})).unwrap()["tracks"][0].as_u64().unwrap());
        app.run("mix.new_bus", json!({"name": "Other"})).unwrap();
        app.run("mix.new_bus", json!({"name": "Aux"})).unwrap();
        app.run("mix.send", json!({"track": kick, "slot": "a", "bus": "Other"})).unwrap();
        app.run("mix.send_level", json!({"track": kick, "slot": "a", "pre_fader": true, "db": -12.0})).unwrap();
        app.run("mix.send", json!({"track": kick, "slot": "b", "bus": "Aux", "level_db": -18.0})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        let shown_mode = |h: &Harness<'_, SoundApp>, label| h.get_by_label(label).accesskit_node().description().map(|mode| mode.to_string());
        let painted = |h: &Harness<'_, SoundApp>, mode: &str| {
            h.output().shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == mode)).count()
        };
        assert_eq!(painted(&h, "PRE"), 1);
        assert_eq!(painted(&h, "POST"), 1);
        assert_eq!(shown_mode(&h, "Send A for Kick").as_deref(), Some("Pre-fader"));
        assert_eq!(shown_mode(&h, "Send B for Kick").as_deref(), Some("Post-fader"));
        assert!(h.state().ui.send_windows.is_empty());

        let before = h.state().engine.session_arc();
        h.get_by_label("Send B for Kick").click();
        h.run();
        let pre_fader = h.get_by_label("Set Pre-fader");
        let remove = h.get_by_label("Remove send");
        assert!(pre_fader.rect().bottom() <= remove.rect().top());
        pre_fader.click();
        h.run();
        assert_eq!(shown_mode(&h, "Send B for Kick").as_deref(), Some("Pre-fader"));
        assert_eq!(painted(&h, "PRE"), 2);
        assert_eq!(painted(&h, "POST"), 0);
        let app = h.state_mut();
        let mut expected = before.track(kick).unwrap().mixer.sends.clone();
        expected[1].as_mut().unwrap().pre_fader = true;
        assert_eq!(app.engine.session().track(kick).unwrap().mixer.sends, expected);
        assert!(app.ui.send_windows.is_empty());
        assert!(app.engine.undo());
        h.run();
        assert_eq!(shown_mode(&h, "Send B for Kick").as_deref(), Some("Post-fader"));
    }

    #[test]
    fn floating_send_displays_the_snapshots_destination_peak() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(true);
        let app = &mut h.state_mut().0;
        let bus = app.engine.session().bus_by_name("Other").unwrap().id;
        app.ui.send_windows.push((kick, 0));
        app.engine.transport.playing = true;
        app.meter_snapshot.main.peaks = vec![1.0, 1.0];
        app.meter_snapshot.tracks.entry(kick).or_default().peaks = vec![0.25];
        app.meter_snapshot.busses.entry(bus).or_default().peaks = vec![0.5];
        h.run();
        let label = "Send A destination meter for Kick";
        assert_eq!(h.get_by_label(label).value().as_deref(), Some("-6.0 dBFS"));

        h.state_mut().0.meter_snapshot.busses.get_mut(&bus).unwrap().peaks[0] = 0.125;
        h.run();
        assert_eq!(h.get_by_label(label).value().as_deref(), Some("-18.1 dBFS"));
    }

    #[test]
    fn floating_send_destination_updates_the_slot_and_preserves_its_envelope() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(true);
        let app = &mut h.state_mut().0;
        app.run("mix.send_level", json!({"track": kick, "slot": "a", "db": -9.0, "pan": 0.5, "pre_fader": true})).unwrap();
        app.run("automation.set_point", json!({"track": kick, "at": 1200, "param": "send_a_level", "value": -15.0})).unwrap();
        app.ui.send_windows.push((kick, 0));
        let before = app.engine.session_arc();
        let old = before.track(kick).unwrap();
        let bus = before.bus_by_name("Aux").unwrap().id;

        h.run();
        let selector = "Send A destination for Kick";
        assert_eq!(h.get_by_label(selector).value().as_deref(), Some("Other"));
        h.get_by_label(selector).click();
        h.run();
        h.get_by_label("Aux").click();
        h.run();
        assert_eq!(h.get_by_label(selector).value().as_deref(), Some("Aux"));
        assert_eq!(h.get_by_label("Send A for Kick").value().as_deref(), Some("Aux"));

        let app = &mut h.state_mut().0;
        let current = app.engine.session().track(kick).unwrap();
        let mut expected = old.mixer.clone();
        expected.sends[0].as_mut().unwrap().target = Route::Bus(bus);
        assert_eq!(current.mixer, expected);
        assert_eq!(current.automation, old.automation);
        assert_eq!(app.ui.send_windows, [(kick, 0)]);
        assert!(app.engine.undo());
        assert_eq!(app.engine.session().track(kick).unwrap().mixer, old.mixer);
    }

    /// Moving an existing send to another bus keeps the Send window as it was.
    #[test]
    fn changing_a_sends_destination_leaves_the_send_window_alone() {
        let _palette = crate::theme::lock_test_palette();
        let (mut h, kick) = kick_send_harness(true);
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        h.get_by_label("Aux").click();
        h.run();
        let (app, _) = h.state();
        let target = app.engine.session().track(kick).and_then(|t| t.mixer.sends.first().cloned().flatten()).map(|s| route_name(app, &s.target));
        assert_eq!(target.as_deref(), Some("Aux"), "the send moved");
        assert!(app.ui.send_windows.is_empty(), "no window opened");
    }

    /// Picks `item` from Kick's send A menu with the Sends Default to preference set to `default`,
    /// and returns the send's level.
    fn level_after_picking(existing_send: bool, default: SendsDefault, item: &str) -> Option<f32> {
        let (mut h, kick) = kick_send_harness(existing_send);
        h.state_mut().0.ui.sends_default = default;
        if existing_send {
            h.state_mut().0.run("mix.send_level", json!({"track": kick.0, "slot": 0, "db": -9.0})).unwrap();
        }
        h.run();
        h.get_by_label("Send A for Kick").click();
        h.run();
        h.get_by_label(item).click();
        h.run();
        let (app, _) = h.state();
        app.engine.session().track(kick).and_then(|t| t.mixer.sends.first().cloned().flatten()).map(|s| s.level_db)
    }

    /// A new send starts at the level set in Preferences › Mixing › Sends Default to (#1423).
    #[test]
    fn a_new_send_starts_at_the_sends_default_preference() {
        let _palette = crate::theme::lock_test_palette();
        assert_eq!(level_after_picking(false, SendsDefault::NegativeInfinity, "Aux"), Some(-144.0));
        assert_eq!(level_after_picking(false, SendsDefault::Unity, "Aux"), Some(0.0));
        assert_eq!(level_after_picking(false, SendsDefault::Unity, "new stereo bus"), Some(0.0));
    }

    /// Moving an existing send to another bus keeps its level, whatever the preference says.
    #[test]
    fn changing_a_sends_destination_keeps_its_level() {
        let _palette = crate::theme::lock_test_palette();
        assert_eq!(level_after_picking(true, SendsDefault::Unity, "Aux"), Some(-9.0));
        assert_eq!(level_after_picking(true, SendsDefault::NegativeInfinity, "Aux"), Some(-9.0));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod assignment_meter_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session};
    use soundcraft_time::Range;

    #[test]
    fn assignment_meters_show_each_live_send_and_independent_mutes_on_a_shared_bus() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let bus = session.add_bus("Shared destination", ChannelFormat::Stereo);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Tone"));
        let background = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Independent bus contributor"));
        session.track_mut(background).unwrap().mixer.output = Route::Bus(bus);
        for (id, signal) in [(track, [0.5, -0.25]), (background, [0.7, 0.1])] {
            let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: signal.map(|value| vec![value; 8_192]).into() };
            let source = soundcraft_engine::io::add_source(&mut session, "Original send test signal", buffer, None, FileFormat::Wav);
            let clip = Clip::audio(session.new_clip_id(), "Test signal", source, 0, 0, 8_192);
            soundcraft_engine::edit::place_clip(&mut session, id, clip);
        }
        let mut engine = soundcraft_engine::Engine::new(session);
        for (slot, gain) in [(0, 0.0), (1, -12.0412)] {
            engine.execute("mix.send", &json!({"track": track, "slot": slot, "bus": "Shared destination"})).unwrap();
            engine.execute("mix.send_level", &json!({"track": track, "slot": slot, "db": gain})).unwrap();
        }
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.ui.window = crate::MainWindow::Mix;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    let session = app.engine.session_arc();
                    let owner = session.track(track).unwrap();
                    for slot in 0..2 {
                        let (rect, _) = ui.allocate_exact_size(vec2(155.0, 20.0), Sense::hover());
                        send_slot(app, ui, owner, slot, rect);
                    }
                    crate::preferences::show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        let meters = ["Send A assignment meter for Tone", "Send B assignment meter for Tone"];
        assert!(h.query_by_label(meters[0]).is_none());
        h.state_mut().run("setup.preferences", json!({"value": true})).unwrap();
        h.run_steps(3);
        h.get_by_label("Metering").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Show Send Assignment Level Meter").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(2);
        assert!(h.state().ui.show_send_assignment_meter);

        let app = h.state_mut();
        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.0);
        let mut pump = |app: &mut SoundApp| {
            app.refresh_playback_monitor();
            callback(&mut [0.0; 512]);
            app.uptime += 0.1;
            app.handle_transport(0.0);
        };
        pump(app);
        h.run_steps(2);
        let read = |h: &Harness<'_, SoundApp>| meters.map(|name| h.get_by_role_and_label(egui::Role::Meter, name).value().unwrap());
        assert_eq!(read(&h), ["-6.0 dBFS", "-18.1 dBFS"]);
        let bus_pcm = soundcraft_mix::render_bus(h.state().engine.session(), bus, Range::new(0, 128), 128);
        assert!(bus_pcm[0][80] > 1.2, "contributions really overlap on the same destination");
        for (slot, expected) in [(0, ["-inf dBFS", "-18.1 dBFS"]), (1, ["-inf dBFS", "-inf dBFS"])] {
            let app = h.state_mut();
            app.run("mix.send_level", json!({"track": track, "slot": slot, "mute": true})).unwrap();
            pump(app);
            h.run_steps(2);
            assert_eq!(read(&h), expected);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod stereo_follow_pan_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{Clip, FileFormat, Session};
    use soundcraft_time::Range;

    #[test]
    fn one_stereo_send_follows_the_main_panner_without_moving_the_other_send() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let [linked, independent] = ["Linked cue", "Independent cue"].map(|name| session.add_bus(name, ChannelFormat::Stereo));
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Voice"));
        let source = soundcraft_engine::io::add_source(
            &mut session,
            "Original cue test tone",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.4; 2048]] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Cue tone", source, 0, 0, 2048);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let mut engine = soundcraft_engine::Engine::new(session);
        engine.execute("edit.select", &json!({"tracks": [track]})).unwrap();
        for (slot, name, pan) in [(0, "Linked cue", 1.0), (1, "Independent cue", -1.0)] {
            engine.execute("mix.send", &json!({"track": track, "slot": slot, "bus": name})).unwrap();
            engine.execute("mix.send_level", &json!({"track": track, "slot": slot, "db": 0.0, "pan": pan})).unwrap();
        }
        engine.execute("mix.pan", &json!({"track": track, "pan": -1.0})).unwrap();
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        open_send_window(&mut app, track, 0);
        let mut h = Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(|ui, app: &mut SoundApp| send_windows(app, ui.ctx()), app);
        h.run_steps(4);
        let measure = |session: &Session| {
            [linked, independent].map(|bus| {
                let pcm = soundcraft_mix::render_bus(session, bus, Range::new(32, 96), 64);
                [pcm[0][4], pcm[1][4]]
            })
        };
        assert_eq!(measure(h.state().engine.session()), [[0.0, 0.4], [0.4, 0.0]]);
        h.get_by_role_and_label(egui::Role::CheckBox, "Follow Main Pan").click();
        h.run_steps(3);
        assert_eq!(measure(h.state().engine.session()), [[0.4, 0.0], [0.4, 0.0]]);
        h.state_mut().run("mix.pan", json!({"track": track, "pan": 1.0})).unwrap();
        assert_eq!(measure(h.state().engine.session()), [[0.0, 0.4], [0.4, 0.0]]);
        h.get_by_role_and_label(egui::Role::CheckBox, "Follow Main Pan").click();
        h.run_steps(3);
        h.state_mut().run("mix.pan", json!({"track": track, "pan": -1.0})).unwrap();
        assert_eq!(measure(h.state().engine.session()), [[0.0, 0.4], [0.4, 0.0]]);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod physical_cue_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{Clip, FileFormat, Session};
    use soundcraft_time::Range;

    #[test]
    fn a_hardware_cue_send_controls_only_the_named_device_pair_after_reopen() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Guide"));
        let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4_096], vec![-0.125; 4_096]] };
        let source = soundcraft_engine::io::add_source(&mut session, "Generated cue signal", buffer, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Cue signal", source, 0, 0, 4_096);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.run("edit.select", json!({"tracks": [track]})).unwrap();
        app.run("window.io_setup", json!({})).unwrap();
        app.ui.sends_default = crate::preferences::SendsDefault::Unity;
        let mut h = Harness::builder()
            .with_size(vec2(1000.0, 850.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    let session = app.engine.session_arc();
                    let owner = session.track(track).unwrap();
                    let (rect, _) = ui.allocate_exact_size(vec2(160.0, 24.0), Sense::hover());
                    send_slot(app, ui, owner, 0, rect);
                    crate::panels::windows::io_setup(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_label("Output Path Name").click();
        h.get_by_label("Output Path Name").type_text("Stage cue");
        h.run_steps(2);
        h.get_by_label("Add Stereo Output").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        let output = session.outputs.iter().find(|output| output.name == "Stage cue").unwrap();
        assert_eq!((output.first_channel, output.format), (2, ChannelFormat::Stereo));
        h.state_mut().run("window.io_setup", json!({})).unwrap();
        h.run_steps(2);
        h.get_by_label("Send A for Guide").click();
        h.run();
        h.get_by_label("Hardware Outputs").click();
        h.run();
        h.get_by_label("Stage cue").click();
        h.run_steps(2);
        let measure = |engine: &soundcraft_engine::Engine, channels: u16| {
            let (player, mut pump) = soundcraft_playback::Player::callback_fixture_with_channels(engine.session_arc(), channels);
            let mut pcm = vec![0.0; 128 * usize::from(channels)];
            player.play(0, None, None);
            pump(&mut pcm);
            pcm.chunks_exact(usize::from(channels)).nth(64).unwrap().to_vec()
        };
        let app = h.state_mut();
        let main = soundcraft_mix::render_range(app.engine.session(), Range::new(0, 128), 128);
        let (player, mut pump) = soundcraft_playback::Player::callback_fixture_with_channels(app.engine.session_arc(), 4);
        let mut live = [0.0; 512];
        player.play(0, None, None);
        pump(&mut live);
        assert_eq!(live[256..260], [0.25, -0.125, 0.25, -0.125]);
        app.run("mix.send_level", json!({"track": track, "slot": 0, "db": -6.0206})).unwrap();
        player.update_session(app.engine.session_arc());
        pump(&mut live);
        assert_eq!(live[256..260], [0.25, -0.125, 0.125, -0.0625]);
        assert_eq!(measure(&app.engine, 3), [0.25, -0.125, 0.0], "the full pair must be available");
        assert_eq!(soundcraft_mix::render_range(app.engine.session(), Range::new(0, 128), 128), main);
        let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-physical-send").unwrap();
        let path = folder.join("Physical cue.scraft");
        app.run("session.save_as", json!({"path": path})).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        reopened.execute("session.open", &json!({"path": path})).unwrap();
        let owner = reopened.session().track(track).unwrap();
        assert_eq!(owner.mixer.sends[0].as_ref().unwrap().target, Route::Hardware("Stage cue".into()));
        assert_eq!(measure(&reopened, 4), [0.25, -0.125, 0.125, -0.0625]);
        reopened.execute("setup.io", &json!({"action": "rename_output", "name": "Stage cue", "new_name": "Headphones"})).unwrap();
        assert_eq!(reopened.session().track(track).unwrap().mixer.sends[0].as_ref().unwrap().target, Route::Hardware("Headphones".into()));
        assert_eq!(measure(&reopened, 4), [0.25, -0.125, 0.125, -0.0625]);
        reopened.execute("setup.io", &json!({"action": "delete_output", "name": "Headphones"})).unwrap();
        assert_eq!(measure(&reopened, 4), [0.25, -0.125, 0.0, 0.0]);
        reopened.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(measure(&reopened, 4), [0.25, -0.125, 0.125, -0.0625]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
