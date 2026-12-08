//! The Mix window: one channel strip per track.

use crate::SoundApp;
use crate::preferences::DelayTimeMode;
use crate::theme::{Tokens, bold, regular, rgb};
use crate::widgets::{
    PannerAccess, PannerEdit, PannerSpeaker, SelectorLabels, db_text, fader_slot, groove, inset, meter_scale, multi_meter, pan_knob, pan_text,
    raised_key, rec_toggle, selector_box_named, shade, surround_panner, text_toggle, track_fader, vgradient,
};
use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;
use soundcraft_model::{ChannelFormat, Route, Speaker, SurroundPan, Track, TrackId, TrackKind};
use soundcraft_playback::MeterSnapshot;

mod output;
mod plugin_menu;
mod record_safe;
mod routing;
mod sends;
mod slots;

pub(crate) use output::{output_window_id, toggle_output_window};
pub use plugin_menu::{instrument_menu, plugin_info, plugin_menu};
pub(crate) use record_safe::menu as record_safe_menu;
pub(crate) use routing::{input_name, output_name, paint_route_color, route_popup};
#[cfg(test)]
use sends::dragged_send_db;
pub(crate) use sends::{Readout, editable_readout, parse_db, parse_pan};
pub(crate) use sends::{open_send_window, send_slot, send_window_id};
pub(crate) use slots::{insert_slot, instrument_slot};

/// Draw floating mixer route controls and dismiss only the frontmost routing window on Escape.
pub(crate) fn floating_route_windows(app: &mut SoundApp, ctx: &egui::Context) {
    // Egui may have closed a popup or ended a text edit earlier in this pass.
    let busy_id = egui::Id::unique("routing_windows_escape");
    let busy = ctx.data(|d| d.get_temp(busy_id)).unwrap_or(false) || app.dialogs.open.is_some() || app.ui.show_search;
    if !busy && crate::framework::escape_pressed(ctx) {
        let doc = app.doc_epoch;
        let mut open: Vec<_> = app.ui.output_windows.iter().map(|&track| output::output_window_id(doc, track)).collect();
        open.extend(app.ui.send_windows.iter().map(|&(track, slot)| sends::send_window_id(doc, track, slot)));
        let front =
            ctx.memory(|memory| memory.layer_ids().map(|layer| layer.id).filter(|id| open.contains(id)).last()).or_else(|| open.last().copied());
        if let Some(close) = front {
            app.ui.output_windows.retain(|&track| output::output_window_id(doc, track) != close);
            app.ui.send_windows.retain(|&(track, slot)| sends::send_window_id(doc, track, slot) != close);
        }
    }
    sends::send_windows(app, ctx);
    output::output_windows(app, ctx);
    let busy = egui::Popup::is_any_open(ctx) || ctx.text_edit_focused();
    ctx.data_mut(|d| d.insert_temp(busy_id, busy));
}

fn default_route_window_position(ctx: &egui::Context, index: usize) -> egui::Pos2 {
    let origin = ctx.pointer_latest_pos().map_or(pos2(200.0, 200.0), |p| p + vec2(24.0, -160.0));
    let offset = index as f32 * 180.0;
    let dx = if origin.x + offset + 180.0 > ctx.content_rect().max.x { -offset } else { offset };
    origin + vec2(dx, 0.0)
}

pub fn strip_width(narrow: bool) -> f32 {
    if narrow { 64.0 } else { 98.0 }
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    crate::docking::show(app, ui, crate::MainWindow::Mix);
}

/// The Mix window in its own native window (Window › Mix in Separate Window), so Edit and Mix can
/// be seen at once, e.g. one per monitor. Closing that window brings Mix back into the main one.
/// Backends without multiple windows show it as a floating egui window instead.
pub fn show_separate(app: &mut SoundApp, ctx: &egui::Context) {
    let title = format!("{}  —  {}", app.engine.session().name, crate::localization::text("Mix"));
    let builder = egui::ViewportBuilder::default().with_title(title).with_inner_size([1100.0, 720.0]).with_min_inner_size([480.0, 320.0]);
    ctx.show_viewport_immediate(crate::regular_windows::mix_viewport(), builder, |ui, _class| {
        ui.set_style(ui.ctx().global_style());
        if std::mem::take(&mut app.focus_mix) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        show(app, ui);
        if ui.ctx().input(|i| i.viewport().close_requested()) {
            separate_closed(app);
        }
    });
}

/// The separate Mix window was closed: Mix goes back into the main window.
pub fn separate_closed(app: &mut SoundApp) {
    app.ui.mix_separate = false;
    app.ui.window = crate::MainWindow::Mix;
}

fn mix_track_visible(track: &Track, filter: Option<soundcraft_model::BusId>) -> bool {
    track.kind != TrackKind::Video && filter.map_or(!track.hidden, |bus| soundcraft_model::track_uses_bus(track, bus))
}

/// Draw the mixer strips, scroll the requested track into view and handle direct track creation.
pub(crate) fn content(app: &mut SoundApp, ui: &mut Ui) {
    // Take the app's snapshot, which already contains the player's readings for this frame.
    let snap = (app.player.is_some() && app.meters_live()).then(|| app.meter_snapshot.clone());
    analog_saturation_controls(app, ui, snap.as_ref());
    meter_source_control(app, ui);
    if let Some(bus) = app.bus_users_filter {
        if let Some(name) = app.engine.session().bus(bus).map(|bus| bus.name.clone()) {
            ui.horizontal(|ui| {
                ui.label(crate::localized_format!("Tracks using {}", name));
                if ui.button(crate::localization::text("Restore Track Visibility")).clicked() {
                    let _ = app.run("view.bus_users", json!({"bus": null}));
                }
            });
        } else {
            app.bus_users_filter = None;
        }
    }
    let ids: Vec<TrackId> = app.engine.session().tracks.iter().filter(|track| mix_track_visible(track, app.bus_users_filter)).map(|t| t.id).collect();
    if ids.is_empty() && app.bus_users_filter.is_some() {
        ui.label(crate::localization::text("No tracks use this bus."));
    }
    // Taken for this frame only: a strip that isn't drawn (hidden track) must not scroll the Mix
    // whenever it comes back. A request made during this frame (the strip's menu) waits for the next.
    let scroll_to = app.mix_scroll_into_view.take();
    egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            for id in ids {
                strip(app, ui, id, snap.as_ref(), scroll_to == Some(id));
            }
            let rest = Rect::from_min_max(pos2(ui.cursor().min.x, ui.clip_rect().min.y), ui.clip_rect().max);
            if rest.width() > 4.0 {
                let resp = ui.interact(rest, ui.scope_id().with("past_strips"), Sense::click());
                if resp.double_clicked() {
                    crate::edit_window::create_track_from_last(app, ui.input(|i| i.modifiers.shift));
                }
                resp.context_menu(|ui| crate::edit_window::create_track_context_menu(app, ui));
            }
        });
    });
}

/// Choose the bus the main meter follows without moving any delivery output.
fn meter_source_control(app: &mut SoundApp, ui: &mut Ui) {
    let source_name = app
        .engine
        .session()
        .edit
        .values
        .get("meter.source_bus")
        .and_then(|id| u64::try_from(*id as u64).ok())
        .and_then(|id| app.engine.session().bus(soundcraft_model::BusId(id)).map(|bus| bus.name.clone()));
    let mut source = source_name.clone().unwrap_or_else(|| crate::localization::text("Main").to_owned());
    let before = source.clone();
    let busses: Vec<String> = app.engine.session().busses.iter().map(|bus| bus.name.clone()).collect();
    egui::ComboBox::new("main_meter_source", crate::localization::text("Main Meter Source")).selected_text(&source).show_ui(ui, |ui| {
        ui.selectable_value(&mut source, crate::localization::text("Main").to_owned(), crate::localization::text("Main"));
        for bus in &busses {
            ui.selectable_value(&mut source, bus.clone(), bus);
        }
    });
    if source != before {
        let path = if source == crate::localization::text("Main") { serde_json::Value::Null } else { json!(source) };
        let _ = app.run("mix.meter_source", json!({"path": path}));
    }
}

fn analog_saturation_controls(app: &mut SoundApp, ui: &mut Ui, snap: Option<&MeterSnapshot>) {
    use soundcraft_model::console::{ConsoleCharacter, ConsoleColoration};

    if !app.ui.mix_views.iter().any(|view| view == "analog_saturation") {
        return;
    }
    let ConsoleColoration { mut enabled, mut bypass, mut drive, mut tone, mut character } = ConsoleColoration::of(&app.engine.session().edit);
    let character_label = |character| {
        crate::localization::text(match character {
            ConsoleCharacter::Soft => "Soft",
            ConsoleCharacter::Firm => "Firm",
        })
    };
    ui.horizontal(|ui| {
        if ui.checkbox(&mut enabled, crate::localization::text("Analog Saturation")).changed() {
            let _ = app.run("options.analog_saturation", json!({"value": enabled}));
        }
        if ui.checkbox(&mut bypass, crate::localization::text("Bypass Analog Saturation")).changed() {
            let _ = app.run("mix.console_coloration", json!({"bypass": bypass}));
        }
        let field = ui
            .add(egui::DragValue::new(&mut drive).range(0.0..=100.0).speed(1.0).suffix("%"))
            .accessible_name(crate::localization::text("Analog Saturation Drive"))
            .on_hover_text(crate::localization::text("Shared drive for audio tracks"));
        if field.changed() {
            let _ = app.engine.execute_merged("mix.console_coloration", &json!({"drive": drive}), "console-drive");
        }
        if field.drag_stopped() || field.lost_focus() {
            app.engine.end_merge();
        }
        let tone_field = ui
            .add(egui::DragValue::new(&mut tone).range(-100.0..=100.0).speed(1.0).prefix(crate::localization::text("Tone ")))
            .accessible_name(crate::localization::text("Analog Saturation Tone"))
            .on_hover_text(crate::localization::text("Negative values darken the sound. Positive values brighten it."));
        if tone_field.changed() {
            let _ = app.engine.execute_merged("mix.console_coloration", &json!({"tone": tone}), "console-tone");
        }
        if tone_field.drag_stopped() || tone_field.lost_focus() {
            app.engine.end_merge();
        }
        let previous = character;
        egui::ComboBox::new("console_character", crate::localization::text("Character")).selected_text(character_label(character)).show_ui(
            ui,
            |ui| {
                for choice in [ConsoleCharacter::Soft, ConsoleCharacter::Firm] {
                    ui.selectable_value(&mut character, choice, character_label(choice));
                }
            },
        );
        if character != previous {
            let _ = app.run("mix.console_coloration", json!({"character": character.id()}));
        }
    });
    let activity = ConsoleColoration::of(&app.engine.session().edit).active().then_some(snap).flatten().and_then(|s| s.main.console_activity);
    ui.horizontal(|ui| {
        let label = crate::localization::text("Master Saturation");
        ui.label(label);
        console_activity_meter(ui, 92.0, activity, crate::localization::text("Master Saturation Activity"));
    });
}

fn console_activity_meter(ui: &mut Ui, width: f32, activity: Option<f32>, label: &str) {
    let level = activity.unwrap_or_default().clamp(0.0, 1.0);
    let value = activity.map_or_else(|| crate::localization::text("Inactive").to_owned(), |_| format!("{:.1}%", level * 100.0));
    let (rect, response) = ui.allocate_exact_size(vec2(width, 17.0), Sense::hover());
    let tokens = Tokens::current();
    let painter = ui.painter().with_clip_rect(rect);
    inset(&painter, rect, tokens.counter_bg);
    let inner = rect.shrink(2.0);
    let fill = Rect::from_min_size(inner.min, vec2(inner.width() * level, inner.height()));
    painter.rect_filled(fill, 0.0, tokens.meter_yellow.gamma_multiply(0.48));
    painter.text(inner.center(), Align2::CENTER_CENTER, &value, regular(9.0), tokens.counter_text);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, label);
        info.current_text_value = Some(value.clone());
        info.value = activity.map(|_| f64::from(level) * 100.0);
        info
    });
    response.on_hover_text(crate::localization::text("Peak signal change from saturation, shown as a percentage of full scale"));
}

/// Format of the destination a track's output feeds (the main mix, a bus, or stereo).
fn output_format(app: &SoundApp, track: &Track) -> ChannelFormat {
    let s = app.engine.session();
    match &track.mixer.output {
        Route::Main => s.main_format(),
        Route::Bus(b) => s.bus(*b).map_or(ChannelFormat::Stereo, |b| b.format),
        _ => ChannelFormat::Stereo,
    }
}

/// Whether the strip pans a track with the surround panner, because its output is multichannel, instead of the stereo pans.
pub(crate) fn surround_panned(app: &SoundApp, track: &Track) -> bool {
    let out_fmt = output_format(app, track);
    out_fmt.channels() > 2 && !out_fmt.is_ambisonic() && !matches!(track.kind, TrackKind::Master | TrackKind::Vca) && track.channels() <= 2
}

/// Speaker dots of a format, placed on the panner square.
fn panner_speakers(fmt: ChannelFormat) -> Vec<PannerSpeaker> {
    let sp = fmt.speakers();
    let layout: Vec<soundcraft_dsp::pan::SpeakerPos> =
        sp.iter().map(|s| soundcraft_dsp::pan::SpeakerPos { az: s.azimuth(), el: s.elevation(), lfe: s.is_lfe() }).collect();
    sp.iter()
        .filter(|s| !s.is_lfe())
        .map(|s| {
            let (x, y) = soundcraft_dsp::pan::azimuth_to_puck(&layout, s.azimuth());
            PannerSpeaker { label: s.label(), x, y, height: s.is_height() }
        })
        .collect()
}

const SURROUND_LEVEL_HEIGHT: f32 = 18.0;

fn surround_pan_controls(app: &mut SoundApp, ui: &mut Ui, track: &Track, fmt: ChannelFormat, size: f32, location: &str) {
    let pan = track.mixer.surround.unwrap_or_else(|| {
        let pan = if track.mixer.pan.len() == 1 { track.mixer.pan.first().copied().unwrap_or(0.0) } else { 0.0 };
        SurroundPan { center: 0.0, ..SurroundPan::from_stereo(pan) }
    });
    let id = track.id;
    let name = &track.name;
    let label = crate::localized_format!("Surround position for {name}, {location}", name = name, location = location);
    let mode = soundcraft_model::surround_height::HeightMode::read(&app.engine.session().edit, id);
    let z = (fmt.has_height() && mode == soundcraft_model::surround_height::HeightMode::Manual).then_some(pan.z);
    use soundcraft_model::surround_path::{Mode, SurroundPath};
    let path = SurroundPath::read(&app.engine.session().edit, id);
    let on_path = path.mode != Mode::Free && SurroundPath::supports(fmt);
    let x = if on_path { path.horizontal(pan.y) } else { pan.x };
    let speakers = panner_speakers(fmt);
    let access = PannerAccess { label: &label, snap_to_speakers: !on_path };
    if let Some(edit) = surround_panner(ui, size, &speakers, (x, pan.y), pan.divergence, z, access) {
        let params = match edit {
            PannerEdit::Position(_, y) if on_path => json!({"track": id, "y": y}),
            PannerEdit::Position(x, y) => json!({"track": id, "x": x, "y": y}),
            PannerEdit::Speaker { x, y, overhead } => {
                if overhead {
                    json!({"track": id, "x": x, "y": y, "z": 1.0})
                } else {
                    json!({"track": id, "x": x, "y": y})
                }
            }
            PannerEdit::Divergence(d) => json!({"track": id, "divergence": d}),
            PannerEdit::Height(h) => json!({"track": id, "z": h}),
        };
        if matches!(edit, PannerEdit::Speaker { .. }) {
            let _ = app.run("mix.surround_pan", params);
        } else {
            let _ = app.engine.execute_merged("mix.surround_pan", &params, &format!("span:{id}"));
        }
    }
    let mut center = pan.center;
    let mut lfe = pan.lfe_db;
    for (speaker, value, key, prefix, unit, range) in
        [(Speaker::C, &mut center, "center", "C ", "%", 0.0..=100.0), (Speaker::Lfe, &mut lfe, "lfe_db", "LFE ", " dB", -144.0..=12.0)]
    {
        if !fmt.speakers().contains(&speaker) {
            continue;
        }
        let label = if speaker == Speaker::C {
            crate::localized_format!("Center contribution for {name}, {location}", name = name, location = location)
        } else {
            crate::localized_format!("LFE level for {name}, {location}", name = name, location = location)
        };
        let control = egui::DragValue::new(value).range(range).prefix(prefix).suffix(unit).max_decimals(1).speed(0.5);
        let response = ui.add_sized(vec2(size, SURROUND_LEVEL_HEIGHT), control).accessible_name(label);
        if response.changed() {
            let _ = app.engine.execute_merged("mix.surround_pan", &json!({"track": id, (key): *value}), &format!("span:{id}:{key}"));
        }
        if response.drag_stopped() || response.lost_focus() {
            app.engine.end_merge();
        }
    }
}

/// Ballistic per-channel meter levels for multichannel strips, kept in egui memory.
/// Pro Tools' names for sections in narrow strips, and in any strip too narrow for the full ones.
fn short_label(text: &str) -> &str {
    match text {
        "INSERTS A-E" => "I A-E",
        "INSERTS F-J" => "I F-J",
        "SENDS A-E" => "S A-E",
        "SENDS F-J" => "S F-J",
        "INSTRUMENT" => "INST",
        _ => text,
    }
}

/// A section's caption. Narrow strips always use the short names, as Pro Tools' Narrow Mix does, so
/// every narrow strip reads the same whatever the UI font: measuring alone left the full name in
/// place wherever a narrower font (egui's built-in face on a system with no fonts) happened to fit.
/// Other strips shorten a name only when it doesn't fit with 4 pt to spare on each side.
fn section_label(ui: &Ui, r: Rect, text: &str, narrow: bool) {
    let p = ui.painter();
    let color = Tokens::current().section_label;
    let source = text;
    let short = crate::localization::text(short_label(source));
    let text = crate::localization::text(source);
    let label = if narrow { short } else { text };
    let mut galley = p.layout_no_wrap(label.to_owned(), bold(10.0), color);
    if galley.size().x > r.width() - 8.0 {
        galley = p.layout_no_wrap(short.to_owned(), bold(10.0), color);
    }
    p.galley(Align2::CENTER_CENTER.anchor_size(pos2(r.center().x, r.min.y + 7.0), galley.size()).min, galley, color);
}

/// Draw one mixer channel strip: preamp, instrument, object, insert and send sections, EQ curve, routing, fader and
/// meters, with its interactions.
/// The height of the strip's footer: volume readout and name plate.
const STRIP_FOOT_H: f32 = 64.0;

/// One mixer strip's geometry and settings, shared by its sections.
struct StripCtx<'a> {
    track: &'a Track,
    id: TrackId,
    r: Rect,
    w: f32,
    x0: f32,
    inner_w: f32,
    narrow: bool,
    selected: bool,
    views: Vec<String>,
    all: bool,
}

impl StripCtx<'_> {
    /// Whether the mixer shows the section named `view`.
    fn shows(&self, view: &str) -> bool {
        self.all || self.views.iter().any(|x| x == view)
    }
}

fn strip(app: &mut SoundApp, ui: &mut Ui, id: TrackId, snap: Option<&MeterSnapshot>, scroll_here: bool) {
    let t = Tokens::current();
    let session = app.engine.session_arc();
    let Some(track) = session.track(id) else { return };
    let narrow = app.ui.narrow_mix;
    let w = strip_width(narrow);
    let h = ui.available_height().max(560.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    if scroll_here {
        // egui stops `item_spacing` short of the edge (the scroll area's, not the strips' 1 pt),
        // which would leave a sliver of the previous strip showing.
        let margin = ui.ctx().global_style().spacing.item_spacing.x;
        ui.scroll_to_rect(r.translate(vec2(margin, 0.0)), Some(egui::Align::Min));
    }
    let selected = soundcraft_model::header_selection::contains(&app.engine.session().edit, id);
    let tint = crate::theme::strip_tint_color(track.color, app.ui.track_tint_brightness, app.ui.track_tint_saturation);
    let tint_amount = if app.ui.mix_views.iter().any(|view| view == "color") { app.ui.track_tint } else { 0.0 };
    let bg = crate::theme::mix_strip_background(&t, tint, selected, tint_amount);
    vgradient(ui.painter(), r, shade(bg, 0.06), bg);
    ui.painter().vline(r.min.x + 0.5, r.y_range(), Stroke::new(1.0, t.edge_light));
    let mut y = r.min.y + 4.0;
    let inner_w = w - 8.0;
    let x0 = r.min.x + 4.0;
    let views = app.ui.mix_views.clone();
    let all = views.iter().any(|x| x == "all");
    let cx = StripCtx { track, id, r, w, x0, inner_w, narrow, selected, views, all };
    // Preamp, instrument and object rows keep their height on every strip so sections line up;
    // their controls only appear on tracks with an input.
    y = preamp_section(app, ui, &cx, y);
    y = instrument_section(app, ui, &cx, y);
    y = object_section(app, ui, &cx, y);
    y = console_track_section(app, ui, &cx, y, snap);
    y = slot_sections(app, ui, &cx, y);
    y = eq_section(ui, &cx, y);
    y = comments_section(app, ui, &cx, y);
    y = io_section(app, ui, &cx, y);
    y = group_selector(app, ui, &cx, y);
    y = pan_section(app, ui, &cx, y);
    y = toggle_rows(app, ui, &cx, y);
    y = delay_readouts(app, ui, &cx, y);
    fader_and_meter(app, ui, &cx, y);
    name_and_readout(app, ui, &cx);
}

fn console_track_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, y: f32, snap: Option<&MeterSnapshot>) -> f32 {
    use soundcraft_model::console::{ConsoleColoration, ConsolePlacement, track_bypassed};

    if !cx.views.iter().any(|view| view == "analog_saturation") {
        return y;
    }
    if cx.track.kind == TrackKind::Audio {
        let edit = &app.engine.session().edit;
        let placement = ConsolePlacement::of(edit, cx.id);
        let bypass = track_bypassed(edit, cx.id);
        let post = placement == ConsolePlacement::Post;
        let text = crate::localization::text(if post { "Post Inserts" } else { "Pre Inserts" });
        let label = crate::localized_format!("Analog Saturation placement for {}", cx.track.name);
        let area = Rect::from_min_size(pos2(cx.x0, y), vec2(cx.inner_w, 17.0));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let button = text_toggle(&mut row, area.size(), text, post, Tokens::current().accent, &label);
        if button.clicked() {
            let next = if post { ConsolePlacement::Pre } else { ConsolePlacement::Post };
            let _ = app.run("mix.console_placement", json!({"track": cx.id, "position": next.id()}));
        }
        let label = crate::localized_format!("Bypass Analog Saturation for {}", cx.track.name);
        let area = area.translate(vec2(0.0, 19.0));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let button = text_toggle(&mut row, area.size(), crate::localization::text("Bypass"), bypass, Tokens::current().accent, &label);
        if button.clicked() {
            let _ = app.run("mix.console_track_bypass", json!({"track": cx.id, "bypass": !bypass}));
        }
        let edit = &app.engine.session().edit;
        let activity = (!cx.track.inactive && !track_bypassed(edit, cx.id) && ConsoleColoration::of(edit).active())
            .then_some(snap)
            .flatten()
            .and_then(|s| s.tracks.get(&cx.id)?.console_activity);
        let area = area.translate(vec2(0.0, 19.0));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let label = crate::localized_format!("Saturation Activity for {}", cx.track.name);
        console_activity_meter(&mut row, area.width(), activity, &label);
    }
    y + 59.0
}

/// Digital trim shared by a plain input strip and the linked-preamp layout.
fn digital_trim_control(app: &mut SoundApp, ui: &mut Ui, rect: Rect, id: TrackId, trim_db: f32) {
    let mut db = trim_db;
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let resp = c
        .add_sized(rect.size(), egui::DragValue::new(&mut db).range(-24.0..=24.0).speed(0.1).suffix(" dB").max_decimals(1))
        .accessible_name(crate::localization::text("Input trim (dB)"));
    if resp.changed() {
        let _ = app.engine.execute_merged("mix.trim", &json!({"tracks": [id.0], "db": db}), &format!("trim:{}", id.0));
    }
    if resp.drag_stopped() || resp.lost_focus() {
        app.engine.end_merge();
    }
}

/// Input gain stage ahead of the inserts (the track's trim).
fn preamp_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, narrow, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    let has_input = matches!(track.kind, TrackKind::Audio | TrackKind::Instrument | TrackKind::Midi);
    if cx.shows("mic_preamps") {
        // Input gain stage ahead of the inserts (the track's trim).
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 34.0));
        inset(ui.painter(), sec, t.strip_section);
        section_label(ui, sec, "PREAMP", narrow);
        if has_input {
            let linked = soundcraft_engine::cmd::linked_preamp(&app.engine, id);
            let row = Rect::from_min_size(pos2(x0 + 6.0, sec.min.y + 15.0), vec2(inner_w - 12.0, 16.0));
            if let Some((binding, hardware_gain, _)) = linked {
                // The linked hardware gain sits beside the digital trim so both stay visible.
                let field = (row.width() - 4.0) * 0.5;
                let trim_rect = Rect::from_min_size(row.min, vec2(field, row.height()));
                let gain_rect = Rect::from_min_size(pos2(row.min.x + field + 4.0, row.min.y), vec2(field, row.height()));
                digital_trim_control(app, ui, trim_rect, id, track.mixer.trim_db);
                let mut gain = hardware_gain.unwrap_or(binding.gain_db);
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(gain_rect));
                let resp = c
                    .add_sized(
                        gain_rect.size(),
                        egui::DragValue::new(&mut gain)
                            .range(*soundcraft_model::preamp::GAIN_RANGE.start()..=*soundcraft_model::preamp::GAIN_RANGE.end())
                            .speed(0.2)
                            .suffix(" dB")
                            .max_decimals(1),
                    )
                    .on_hover_text(crate::localized_format!("{} channel {}", binding.device, binding.channel))
                    .accessible_name(crate::localization::text("Preamp gain (dB)"));
                if resp.changed() {
                    let _ = app.engine.execute_merged("mix.preamp_gain", &json!({"track": id.0, "db": gain}), &format!("preamp-gain:{}", id.0));
                }
                if resp.drag_stopped() || resp.lost_focus() {
                    app.engine.end_merge();
                }
            } else {
                digital_trim_control(app, ui, row, id, track.mixer.trim_db);
            }
        }
        y = sec.max.y + 4.0;
    }
    y
}

/// The instrument slot.
fn instrument_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, narrow, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    if cx.shows("instruments") {
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 34.0));
        inset(ui.painter(), sec, t.strip_section);
        section_label(ui, sec, "INSTRUMENT", narrow);
        let sr = Rect::from_min_size(pos2(x0 + 2.0, sec.min.y + 16.0), vec2(inner_w - 4.0, 15.0));
        let slot = track.mixer.inserts.iter().position(|i| i.as_ref().is_some_and(|i| plugin_info(&i.plugin).is_some_and(|p| p.is_instrument)));
        match slot {
            _ if track.kind == TrackKind::Instrument => instrument_slot(app, ui, track, sr),
            Some(k) => insert_slot(app, ui, track, k, sr),
            None if track.kind == TrackKind::Midi => {
                ui.painter().text(sr.center(), Align2::CENTER_CENTER, crate::localization::text("MIDI in: all"), regular(9.0), t.text_dim);
            }
            None => {}
        }
        y = sec.max.y + 4.0;
    }
    y
}

/// The object/bed switch.
fn object_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, x0, inner_w, .. } = *cx;
    let has_input = matches!(track.kind, TrackKind::Audio | TrackKind::Instrument | TrackKind::Midi);
    if cx.shows("object") {
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 20.0));
        if has_input {
            let on = app.engine.session().edit.flag(&format!("object.{}", id.0));
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(sec));
            let label = egui::RichText::new(crate::localization::text(if on { "OBJECT" } else { "BED" })).font(bold(9.0));
            if c.add_sized(sec.size(), egui::Button::new(label).selected(on))
                .on_hover_text(crate::localization::text("Route as an immersive object or to the bed"))
                .clicked()
            {
                let _ = app.run("track.object", json!({"tracks": [id.0], "object": !on}));
            }
        }
        y = sec.max.y + 4.0;
    }
    y
}

/// The insert and send sections.
fn slot_sections(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, narrow, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    for (key, title, off, is_send) in [
        ("inserts_ae", "INSERTS A-E", 0usize, false),
        ("inserts_fj", "INSERTS F-J", 5, false),
        ("sends_ae", "SENDS A-E", 0, true),
        ("sends_fj", "SENDS F-J", 5, true),
    ] {
        if !cx.shows(key) {
            continue;
        }
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 16.0 + 5.0 * 17.0));
        inset(ui.painter(), sec, t.strip_section);
        section_label(ui, sec, title, narrow);
        for k in 0..5 {
            let sr = Rect::from_min_size(pos2(x0 + 2.0, sec.min.y + 15.0 + k as f32 * 17.0), vec2(inner_w - 4.0, 15.0));
            if is_send {
                send_slot(app, ui, track, off + k, sr);
            } else {
                insert_slot(app, ui, track, off + k, sr);
            }
        }
        y = sec.max.y + 4.0;
    }
    y
}

/// The EQ curve.
fn eq_section(ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    if cx.shows("eq_curve") {
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 40.0));
        ui.painter().rect_filled(sec, 2.0, Color32::from_rgb(14, 18, 22));
        let eq = track.mixer.inserts.iter().flatten().find(|i| i.plugin == "eq_7band" || i.plugin == "eq_1band");
        if let Some(ins) = eq {
            let n = 40;
            let freqs: Vec<f32> = (0..n).map(|i| 20.0 * 1000f32.powf(i as f32 / (n - 1) as f32)).collect();
            let params: Vec<(&str, f32)> = ins.params.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            let resp = if ins.plugin == "eq_7band" {
                soundcraft_dsp::eq7_response(&params, &freqs, 48_000.0)
            } else {
                soundcraft_dsp::eq1_response(&params, &freqs, 48_000.0)
            };
            let pts: Vec<egui::Pos2> = resp
                .iter()
                .enumerate()
                .map(|(i, db)| {
                    pos2(sec.min.x + sec.width() * i as f32 / (n - 1) as f32, sec.center().y - db.clamp(-18.0, 18.0) / 18.0 * sec.height() * 0.45)
                })
                .collect();
            ui.painter().add(egui::Shape::line(pts, Stroke::new(1.5, t.counter_text)));
        } else {
            ui.painter().line_segment(
                [pos2(sec.min.x + 2.0, sec.center().y), pos2(sec.max.x - 2.0, sec.center().y)],
                Stroke::new(1.0, Color32::from_rgb(60, 70, 80)),
            );
        }
        y = sec.max.y + 4.0;
    }
    y
}

/// The comments field.
fn comments_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, narrow, x0, inner_w, .. } = *cx;
    if cx.shows("comments") {
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 44.0));
        let mut c = track.comments.clone();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sec));
        let hint = if narrow { "" } else { crate::localization::text("comments") };
        let field = crate::widgets::named_text_field(
            child.add(egui::TextEdit::multiline(&mut c).desired_width(inner_w).desired_rows(2).hint_text(hint).font(regular(10.0))),
            &crate::localized_format!("Comments for {}", track.name),
        );
        if field.changed() {
            let _ = app.engine.execute_merged("track.comments", &json!({"track": id.0, "comments": c}), &format!("comments:{}", id.0));
        }
        y = sec.max.y + 4.0;
    }
    y
}

/// Whether a track shows an input selector. A master fader has no input of its own:
/// it only shows the output of the path it controls.
pub(crate) fn has_input_selector(kind: TrackKind) -> bool {
    kind != TrackKind::Master
}

/// Input (except on master faders), output and automation mode selectors.
fn io_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, narrow, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    if cx.shows("io") {
        let has_input = has_input_selector(track.kind);
        let sec = Rect::from_min_size(pos2(x0, y), vec2(inner_w, 16.0 + 2.0 * 18.0 + 30.0));
        inset(ui.painter(), sec, t.strip_section);
        section_label(ui, sec, "I / O", narrow);
        let in_r = Rect::from_min_size(pos2(x0 + 2.0, sec.min.y + 15.0), vec2(inner_w - 4.0, 16.0));
        let out_r = if has_input { Rect::from_min_size(pos2(x0 + 2.0, sec.min.y + 33.0), vec2(inner_w - 4.0, 16.0)) } else { in_r };
        if has_input {
            let mut c = ui.new_child(egui::UiBuilder::new().id_salt(("mix-input", id.0)).max_rect(in_r));
            let input = input_name(app, track);
            let resp = selector_box_named(
                &mut c,
                in_r.width(),
                in_r.height(),
                &input,
                t.text,
                SelectorLabels {
                    name: &crate::localized_format!("Input for {}", track.name),
                    value: &input,
                    tooltip: crate::localization::text("Input"),
                },
            );
            paint_route_color(app, &c, resp.rect, &track.mixer.input);
            route_popup(app, &resp, id, true);
        }
        let mut c = ui.new_child(egui::UiBuilder::new().id_salt(("mix-output", id.0)).max_rect(out_r));
        output_selector(app, &mut c, track, out_r.size());
        let am_r = Rect::from_min_size(pos2(x0 + 2.0, sec.min.y + 15.0 + 2.0 * 18.0), vec2(inner_w - 4.0, 16.0));
        automation_selector(app, ui, cx, am_r);
        y = sec.max.y + 4.0;
    }
    y
}

fn output_selector(app: &mut SoundApp, ui: &mut Ui, track: &Track, size: egui::Vec2) {
    let t = Tokens::current();
    let output = output_name(app, track);
    let failure = routing::output_dsp_failure(app, track.id);
    let visible = failure.as_ref().map_or_else(|| output.clone(), |_| format!("DSP! {output}"));
    let value = failure.as_ref().map_or_else(|| output.clone(), |reason| format!("{output} · {reason}"));
    let resp = selector_box_named(
        ui,
        size.x,
        size.y,
        &visible,
        if failure.is_some() { t.mute } else { t.text },
        SelectorLabels { name: &crate::localized_format!("Output for {}", track.name), value: &value, tooltip: crate::localization::text("Output") },
    );
    paint_route_color(app, ui, resp.rect, &track.mixer.output);
    route_popup(app, &resp, track.id, false);
}

fn automation_selector(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, rect: Rect) {
    use soundcraft_model::{AutomationMode, automation_write_safe};

    let StripCtx { track, id, narrow, .. } = *cx;
    let mode = track.mixer.automation_mode;
    let mut safe = automation_write_safe(&app.engine.session().edit, id);
    let tokens = Tokens::current();
    let color = if mode == AutomationMode::Off {
        tokens.text_dim
    } else if mode == AutomationMode::Read || safe {
        tokens.auto_read
    } else {
        tokens.auto_write
    };
    let mode_label = crate::localization::text(mode.label());
    let full_label = if safe { crate::localized_format!("auto {} · Safe", mode_label) } else { crate::localized_format!("auto {}", mode_label) };
    let label = match (safe, narrow, mode) {
        (true, _, _) => crate::localization::text("Safe"),
        (false, true, AutomationMode::TouchLatch) => "t/l",
        (false, true, _) | (false, false, AutomationMode::TouchLatch) => mode_label,
        _ => &full_label,
    };
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let response = selector_box_named(
        &mut row,
        rect.width(),
        rect.height(),
        label,
        color,
        SelectorLabels { name: &crate::localized_format!("Automation mode for {}", track.name), value: &full_label, tooltip: &full_label },
    );
    egui::Popup::menu(&response).show(|ui| {
        for choice in AutomationMode::ALL {
            if ui.selectable_label(choice == mode, crate::localization::text(choice.label())).clicked() {
                let _ = app.run("mix.automation_mode", json!({"track": id, "mode": choice.label()}));
            }
        }
        ui.separator();
        if ui.checkbox(&mut safe, crate::localization::text("Automation Safe")).changed() {
            let _ = app.run("automation.track_safe", json!({"track": id, "value": safe}));
        }
        if track.mixer.vca.is_some() {
            let mut enabled = app.engine.session().edit.flag(&soundcraft_model::vca_ride_flag(id));
            if ui.checkbox(&mut enabled, crate::localization::text("Compensate VCA While Writing")).changed() {
                let _ = app.run("automation.vca_compensate", json!({"track": id, "value": enabled}));
            }
        }
        if ui.add_enabled(app.can_release_latch(id), egui::Button::new(crate::localization::text("Release Latched Automation"))).clicked() {
            if let Err(error) = app.run("automation.release_latched", json!({"track": id})) {
                app.ui.status = crate::localization::error_text(&error);
            }
            ui.close();
        }
    });
}

/// The group selector.
fn group_selector(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, narrow, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    // Group selector.
    let no_group = if narrow { "nogrp" } else { "no group" };
    let gname = app
        .engine
        .session()
        .groups
        .iter()
        .find(|g| g.members.contains(&id))
        .map_or(crate::localization::text(no_group).to_string(), |g| g.name.clone());
    let gr = Rect::from_min_size(pos2(x0 + 2.0, y), vec2(inner_w - 4.0, 16.0));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(gr));
    let _ = selector_box_named(
        &mut c,
        gr.width(),
        gr.height(),
        &gname,
        t.text_dim,
        SelectorLabels { name: &crate::localized_format!("Group for {}", track.name), value: &gname, tooltip: crate::localization::text("Group") },
    );
    y += 22.0;
    y
}

/// Pan: a surround panner when the output is multichannel, else the stereo knobs.
fn pan_section(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    // Pan: a surround panner when the output is multichannel, else the stereo knobs.
    let out_fmt = output_format(app, track);
    if surround_panned(app, track) {
        let size = (inner_w - 4.0).min(88.0);
        let rows = if out_fmt.has_height() { 2.0 } else { 1.0 };
        let levels = [Speaker::C, Speaker::Lfe].iter().filter(|speaker| out_fmt.speakers().contains(speaker)).count();
        let height = size + rows * 12.0 + levels as f32 * (SURROUND_LEVEL_HEIGHT + 1.0);
        let pr = Rect::from_min_size(pos2(x0 + (inner_w - size) * 0.5, y), vec2(size, height));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(pr).layout(egui::Layout::top_down(egui::Align::Min)));
        c.spacing_mut().item_spacing.y = 1.0;
        surround_pan_controls(app, &mut c, track, out_fmt, size, crate::localization::text("Mix strip"));
        y += height + 6.0;
    } else if !track.mixer.pan.is_empty() && track.kind != TrackKind::Vca {
        let n = track.mixer.pan.len().min(2);
        let ks = if n == 2 { (inner_w / 2.0 - 6.0).min(32.0) } else { 34.0 };
        for i in 0..n {
            let cx = if n == 2 { x0 + inner_w * (0.25 + 0.5 * i as f32) } else { x0 + inner_w * 0.5 };
            let kr = Rect::from_center_size(pos2(cx, y + 17.0), vec2(ks, ks));
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(kr));
            let mut v = track.mixer.pan.get(i).copied().unwrap_or(0.0);
            let before = v;
            let resp = pan_knob(&mut c, ks, &mut v, "Pan (drag; double-click centres)");
            if (v - before).abs() > f32::EPSILON {
                app.set_pan_merged(id, i, v, &format!("pan:{}:{i}", id.0));
            }
            let _ = resp;
            let pr = Rect::from_center_size(pos2(cx, y + 42.0), vec2(ks + 8.0, 13.0));
            inset(ui.painter(), pr, t.counter_bg);
            let (_, entered) = editable_readout(
                ui,
                pr,
                ui.scope_id().with(("pan-value", id.0, i)),
                Readout {
                    name: &crate::localized_format!("{} pan {}", track.name, i + 1),
                    display: &pan_text(v),
                    edit_initial: &format!("{:.0}", v * 100.0),
                    parse: parse_pan,
                    reset: 0.0,
                },
            );
            if let Some(v) = entered {
                app.set_pan_merged(id, i, v, &format!("pan:{}:{i}", id.0));
            }
        }
        y += 54.0;
    }
    y
}

/// Rec / Input / Solo / Mute.
fn toggle_rows(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, mut y: f32) -> f32 {
    let StripCtx { track, id, x0, inner_w, .. } = *cx;
    let t = Tokens::current();
    // Rec / Input / Solo / Mute.
    let bw = (inner_w - 6.0) / 2.0;
    let mut row = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(x0, y), vec2(inner_w, 20.0))).layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    row.spacing_mut().item_spacing.x = 6.0;
    if track.kind.has_playlist() {
        let direct = track.mixer.input_monitor;
        let (input_mark, lit, input_label) = match (app.ui.console_monitor_indicators, direct) {
            (false, _) => ("I", direct, crate::localized_format!("Input monitoring for {}", track.name)),
            (true, false) => ("P", true, crate::localized_format!("Playback monitoring for {}", track.name)),
            (true, true) => ("D", false, crate::localized_format!("Direct input monitoring for {}", track.name)),
        };
        if text_toggle(&mut row, vec2(bw, 18.0), input_mark, lit, t.input, &input_label).clicked() {
            let _ = app.run("mix.input_monitor", json!({"track": id.0}));
        }
        let (record_label, armed, record_command) = if track.kind == TrackKind::Audio && app.use_track_punch_controls() {
            let active = app.track_punches.contains_key(&id);
            let eligible = app.engine.session().edit.flag(&format!("mix.trackpunch_eligible.{}", id.0));
            let label = if active {
                crate::localized_format!("Track punch for {}", track.name)
            } else if eligible {
                crate::localized_format!("Track punch ready for {}", track.name)
            } else {
                crate::localized_format!("Track punch unavailable for {}", track.name)
            };
            (label, active, "transport.track_punch")
        } else {
            (crate::localized_format!("Record enable for {}", track.name), track.mixer.record_arm, "mix.record_arm")
        };
        let record = rec_toggle(&mut row, vec2(bw, 18.0), armed, &record_label);
        record_safe_menu(app, &row, id, &record);
        if record.clicked() {
            let _ = app.run(record_command, json!({"track": id.0}));
        }
    }
    y += 22.0;
    let mut row = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(x0, y), vec2(inner_w, 20.0))).layout(egui::Layout::left_to_right(egui::Align::Min)),
    );
    row.spacing_mut().item_spacing.x = 6.0;
    if track.kind != TrackKind::Master {
        let solo_label = crate::localized_format!("Solo for {}", track.name);
        let solo = solo_button(app, &mut row, track, vec2(bw, 18.0), &solo_label);
        if solo.clicked() {
            let _ = app.run("mix.solo", json!({"track": id.0}));
        }
        let mute_label = crate::localized_format!("Mute for {}", track.name);
        let mute = text_toggle(&mut row, vec2(bw, 18.0), "M", app.mute_button_value(track), t.mute, &mute_label);
        app.hold_mute_button(id, &mute);
    }
    y += 26.0;
    y
}

fn solo_button(app: &SoundApp, ui: &mut Ui, track: &Track, size: egui::Vec2, label: &str) -> egui::Response {
    let lit = app.solo_button_value(track);
    let color = Tokens::current().solo;
    if track.kind != TrackKind::Video && app.follows_linked_solo() {
        ui.add_enabled_ui(false, |ui| text_toggle(ui, size, "S", lit, color, label))
            .inner
            .on_disabled_hover_text(crate::localization::text("Solo follows the transport leader"))
    } else {
        text_toggle(ui, size, "S", lit, color, label)
    }
}

fn delay_readouts(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, y: f32) -> f32 {
    if !cx.shows("delay_compensation") {
        return y;
    }
    let mode = app.ui.delay_time_mode;
    let rate = app.engine.session().sample_rate.hz();
    let delay = app.meter_snapshot.tracks.get(&cx.id).and_then(|meter| meter.delay).filter(|_| !cx.track.inactive);
    let mut column = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(cx.x0, y), vec2(cx.inner_w, 99.0))).layout(egui::Layout::top_down(egui::Align::Min)),
    );
    column.spacing_mut().item_spacing.y = 0.0;
    let t = Tokens::current();
    for (short, label, value, excess) in [
        (
            "Delay",
            crate::localized_format!("Reported insert delay for {}", cx.track.name),
            delay.map(|delay| delay.reported),
            delay.map_or(0, soundcraft_mix::StripDelay::excess),
        ),
        ("Comp", crate::localized_format!("Applied delay compensation for {}", cx.track.name), delay.map(|delay| delay.compensation), 0),
    ] {
        let accessible_value =
            value.map_or_else(|| crate::localization::text("Unavailable").to_owned(), |samples| mode.format_samples(samples, rate));
        let number = match mode {
            DelayTimeMode::Samples => value.map_or_else(|| "–".into(), |samples| samples.to_string()),
            DelayTimeMode::Milliseconds if value.is_some() => accessible_value.clone(),
            DelayTimeMode::Milliseconds => "–".into(),
        };
        let (r, resp) = column.allocate_exact_size(vec2(cx.inner_w, 14.0), Sense::hover());
        inset(column.painter(), r, t.counter_bg);
        let painter = column.painter().with_clip_rect(r);
        let caption = crate::localization::text(if excess > 0 { "Limit" } else { short });
        let color = if excess > 0 { t.meter_red } else { t.text_dim };
        let caption_rect = painter.text(r.left_center() + vec2(2.0, 0.0), Align2::LEFT_CENTER, caption, regular(8.5), color);

        let width = (r.max.x - caption_rect.max.x - 5.0).max(1.0);
        let mut job = egui::text::LayoutJob::simple(number, regular(9.0), t.counter_text, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        let galley = painter.layout_job(job);
        let at = r.right_center() - vec2(galley.size().x + 2.0, galley.size().y * 0.5);
        painter.galley(at, galley, t.counter_text);
        resp.widget_info(|| {
            // Status readouts carry both a name and a value in AccessKit.
            let mut info = egui::WidgetInfo::labeled(egui::Role::Status, true, &label);
            info.current_text_value = Some(accessible_value.clone());
            info
        });
        if excess > 0 {
            let warning = if mode == DelayTimeMode::Milliseconds
                && let Some(scale) = mode.samples_per_unit(rate)
            {
                crate::localized_format!("{} ms above the compensation limit", mode.format_number(excess as f64 / scale))
            } else {
                crate::localized_format!("{} samples above the compensation limit", excess)
            };
            resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(warning.clone()));
            resp.on_hover_text(format!("{label} · {accessible_value}\n{warning}"));
        } else {
            resp.on_hover_text(format!("{label} · {accessible_value}"));
        }
    }
    if cx.track.kind != TrackKind::Vca {
        let ignore = app.engine.session().edit.flag(&soundcraft_model::ignore_reported_delay_flag(cx.id));
        let label = crate::localized_format!("Ignore reported delay for {}", cx.track.name);
        let button = text_toggle(&mut column, vec2(cx.inner_w, 17.0), crate::localization::text("Ignore"), ignore, t.accent, &label);
        if button.clicked() {
            let _ = app.run("mix.ignore_reported_delay", json!({"track": cx.id, "value": !ignore}));
        }
    }
    manual_delay_controls(app, &mut column, cx);
    if cx.track.kind == TrackKind::Audio {
        let force = app.engine.session().edit.flag(&soundcraft_model::force_monitor_compensation_flag(cx.id));
        let label = crate::localized_format!("Force delay compensation while monitoring {}", cx.track.name);
        if text_toggle(&mut column, vec2(cx.inner_w, 17.0), crate::localization::text("Force"), force, t.accent, &label).clicked() {
            let _ = app.run("mix.force_monitor_compensation", json!({"track": cx.id, "value": !force}));
        }
    }
    y + 100.0
}

fn manual_delay_controls(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>) {
    if !soundcraft_model::supports_manual_delay(cx.track.kind) {
        return;
    }
    let (samples, bypassed) = soundcraft_model::manual_delay(&app.engine.session().edit, cx.id);
    let mode = app.ui.delay_time_mode;
    let rate = app.engine.session().sample_rate.hz();
    let Some(scale) = mode.samples_per_unit(rate) else { return };
    let (label, suffix) = match mode {
        DelayTimeMode::Samples => (crate::localized_format!("Manual delay offset for {} in samples", cx.track.name), ""),
        DelayTimeMode::Milliseconds => (crate::localized_format!("Manual delay offset for {} in milliseconds", cx.track.name), " ms"),
    };
    let mut value = f64::from(samples) / scale;
    let max = f64::from(soundcraft_model::MAX_DELAY_COMPENSATION_SAMPLES) / scale;
    let field = ui
        .push_id(("manual_delay_time_mode", mode), |ui| {
            let input = egui::DragValue::new(&mut value)
                .range(-max..=max)
                .speed(1.0 / scale)
                .max_decimals(if mode == DelayTimeMode::Samples { 0 } else { 3 })
                .update_while_editing(mode == DelayTimeMode::Samples)
                .custom_formatter(move |value, _| mode.format_number(value))
                .suffix(suffix);
            ui.add_sized(vec2(cx.inner_w, 17.0), input).accessible_name(&label).on_hover_text(label)
        })
        .inner;
    let edited_samples = (value * scale).round() as i32;
    if field.changed() && edited_samples != samples {
        let _ =
            app.engine.execute_merged("mix.manual_delay", &json!({"track": cx.id, "samples": edited_samples}), &format!("manual_delay:{}", cx.id.0));
    }
    if field.drag_stopped() || field.lost_focus() {
        app.engine.end_merge();
    }
    let label = crate::localized_format!("Bypass manual delay offset for {}", cx.track.name);
    if text_toggle(ui, vec2(cx.inner_w, 17.0), crate::localization::text("Bypass"), bypassed, Tokens::current().accent, &label).clicked() {
        let _ = app.run("mix.manual_delay", json!({"track": cx.id, "bypass": !bypassed}));
    }
}

/// The fader and its meter.
fn fader_and_meter(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>, y: f32) {
    let StripCtx { track, id, narrow, x0, inner_w, r, .. } = *cx;
    let t = Tokens::current();
    // Fader + meter.
    let fh = (r.max.y - STRIP_FOOT_H - y).max(120.0);
    let session = app.engine.session();
    let strip_fmt = match (track.kind, &track.mixer.output) {
        (TrackKind::Master, Route::Bus(bus)) => session.bus(*bus).map_or_else(|| session.main_format(), |bus| bus.format),
        (TrackKind::Master, _) => session.main_format(),
        _ => track.format,
    };
    let wide_meter = strip_fmt.channels() > 2;
    let combined_rule = session.edit.flag("meter.combined_gain_reduction");
    let profile = soundcraft_model::metering::MeterConfig::from_edit(&session.edit).for_track(Some(track.kind));
    let fr = Rect::from_min_size(pos2(x0, y), vec2(inner_w * if wide_meter { 0.45 } else { 0.6 }, fh));
    if let Some((db, ignore_groups)) =
        track_fader(ui, fr, app.displayed_volume(track), ui.scope_id().with(("fader", id.0)), &format!("{} level", track.name))
    {
        app.drag_track_fader(id, db, ignore_groups);
    }
    let md = app.meters.get(&id).copied().unwrap_or_default();
    let gr = app.meter_snapshot.tracks.get(&id).map_or(
        md.gr,
        |meter| {
            if combined_rule { meter.combined_gain_reduction_db } else { meter.gain_reduction_db }
        },
    );
    let slot = fader_slot(fr);
    let mr = Rect::from_min_max(pos2(fr.max.x + 4.0, slot.min.y - 5.0), pos2(x0 + inner_w - 2.0, slot.max.y + if wide_meter { 17.0 } else { 1.0 }));
    if !narrow && !wide_meter {
        meter_scale(ui.painter(), mr, mr.min.x - 1.0, profile.reference_dbfs);
    }
    let all_chans = strip_fmt.channels().min(soundcraft_mix::MAX_CHANNELS);
    let chans = strip_fmt.channels().min(2);
    if all_chans > 2 {
        // One bar per channel, labelled (L R C LFE …).
        let labels: Vec<String> = (0..all_chans).map(|c| strip_fmt.channel_label(c)).collect();
        let level = md.level.get(..all_chans).unwrap_or_default();
        let hold = md.hold.get(..all_chans).unwrap_or_default();
        multi_meter(ui, mr, level, hold, &labels, md.clip, &profile);
    } else if chans >= 2 {
        let mw = mr.width() / 2.0 - 1.0;
        crate::widgets::meter_with(ui, Rect::from_min_size(mr.min, vec2(mw, mr.height())), md.level[0], md.hold[0], md.clip, &profile);
        crate::widgets::meter_with(
            ui,
            Rect::from_min_size(pos2(mr.min.x + mw + 2.0, mr.min.y), vec2(mw, mr.height())),
            md.level[1],
            md.hold[1],
            md.clip,
            &profile,
        );
    } else {
        crate::widgets::meter_with(ui, mr, md.level[0], md.hold[0], md.clip, &profile);
    }
    let gr_rect = Rect::from_center_size(pos2(mr.center().x, mr.min.y - 8.0), vec2(40.0, 12.0));
    let gr_resp = ui.interact(gr_rect, ui.scope_id().with(("gr-rule", id.0)), Sense::click());
    let rule = if combined_rule { "combined" } else { "compressor" };
    gr_resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, crate::localized_format!("Gain reduction for {}: {:.0} dB ({})", track.name, gr, rule))
    });
    if gr > 0.1 {
        ui.painter().text(pos2(mr.center().x, mr.min.y - 3.0), Align2::CENTER_BOTTOM, format!("-{gr:.0}"), regular(8.0), t.meter_yellow);
    }
    if gr_resp.clicked() {
        let _ = app.run("mix.gr_meter_rule", json!({"rule": if combined_rule { "compressor" } else { "combined" }}));
    }
}

/// Volume readout, kind label and name plate.
fn name_and_readout(app: &mut SoundApp, ui: &mut Ui, cx: &StripCtx<'_>) {
    let StripCtx { track, id, x0, inner_w, r, w, selected, .. } = *cx;
    let t = Tokens::current();
    // Volume readout and name.
    let vr = Rect::from_min_size(pos2(x0 + 4.0, r.max.y - STRIP_FOOT_H + 4.0), vec2(inner_w - 8.0, 15.0));
    inset(ui.painter(), vr, t.counter_bg);
    let volume = app.displayed_volume(track);
    let (_, entered) = editable_readout(
        ui,
        vr,
        ui.scope_id().with(("volume-value", id.0)),
        Readout {
            name: &crate::localized_format!("{} volume", track.name),
            display: &db_text(volume),
            edit_initial: &format!("{volume:.1}"),
            parse: parse_db,
            reset: 0.0,
        },
    );
    if let Some(db) = entered {
        app.move_track_fader(id, db, false);
    }
    let kind = match track.kind {
        TrackKind::Audio => "audio",
        TrackKind::Aux => "aux",
        TrackKind::Master => "master",
        TrackKind::Midi => "midi",
        TrackKind::Instrument => "inst",
        TrackKind::Vca => "vca",
        TrackKind::Folder => "folder",
        TrackKind::Video => "video",
    };
    ui.painter().text(pos2(vr.center().x, vr.max.y + 9.0), Align2::CENTER_CENTER, crate::localization::text(kind), regular(9.5), t.text);
    let nr = Rect::from_min_size(pos2(x0, r.max.y - 26.0), vec2(inner_w, 18.0));
    ui.painter().rect(
        nr,
        CornerRadius::same(2),
        if selected { t.name_field_sel } else { t.name_field },
        Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Inside,
    );
    ui.painter().with_clip_rect(nr).text(nr.center(), Align2::CENTER_CENTER, &track.name, bold(12.0), t.text_dark);
    let nresp = ui.interact(nr, ui.scope_id().with(("strip_name", id.0)), Sense::click());
    if nresp.clicked() {
        let filter = app.bus_users_filter;
        crate::edit_window::click_track(app, id, ui.input(|i| i.modifiers), |_, t| mix_track_visible(t, filter));
    }
    if nresp.double_clicked() {
        app.dialogs.open_rename_track(id, &track.name);
    }
    nresp.context_menu(|ui| crate::edit_window::track_context_menu(app, ui, id));
    if app.ui.mix_views.iter().any(|v| v == "color") {
        ui.painter().rect_filled(Rect::from_min_size(pos2(r.min.x, r.max.y - 5.0), vec2(w, 5.0)), 0.0, rgb(track.color));
    }
    ui.painter().line_segment([pos2(r.max.x, r.min.y), pos2(r.max.x, r.max.y)], Stroke::new(1.0, t.border));
}

#[cfg(test)]
mod tests {
    use super::{Readout, dragged_send_db, editable_readout, parse_db, parse_pan};
    use crate::SoundApp;
    use egui::{Event, Modifiers, PointerButton, Rect, pos2, vec2};
    use serde_json::json;
    use soundcraft_model::{TrackId, TrackKind};
    use soundcraft_playback::MeterSnapshot;

    #[test]
    fn mix_strip_shows_processor_delay_and_compensation_for_each_track() {
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("window.mix", json!({})).unwrap();
        let slow = app.run("track.new", json!({"name": "Latent"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        let aligned = app.run("track.new", json!({"name": "Aligned"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        app.run("view.mix_section", json!({"section": "delay_compensation"})).unwrap();
        app.meter_snapshot.tracks.entry(slow).or_default().delay = Some(soundcraft_mix::StripDelay { reported: 480, compensation: 0 });
        app.meter_snapshot.tracks.entry(aligned).or_default().delay = Some(soundcraft_mix::StripDelay { reported: 0, compensation: 480 });
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        for (label, expected) in [
            ("Reported insert delay for Latent", "480 samples"),
            ("Applied delay compensation for Latent", "0 samples"),
            ("Reported insert delay for Aligned", "0 samples"),
            ("Applied delay compensation for Aligned", "480 samples"),
        ] {
            assert_eq!(h.get_by_label(label).value().as_deref(), Some(expected));
        }

        let over_limit = soundcraft_mix::StripDelay { reported: u32::MAX as usize, compensation: 0 };
        h.state_mut().meter_snapshot.tracks.get_mut(&slow).unwrap().delay = Some(over_limit);
        h.state_mut().ui.narrow_mix = true;
        h.run_steps(2);
        let over_limit_readout = h.get_by_label("Reported insert delay for Latent");
        let warning = format!("{} samples above the compensation limit", over_limit.excess());
        assert_eq!(over_limit_readout.value().as_deref(), Some("4294967295 samples"));
        assert_eq!(over_limit_readout.accesskit_node().description(), Some(warning));
        assert_eq!(h.get_by_label("Applied delay compensation for Latent").value().as_deref(), Some("0 samples"));
        assert!(
            h.get_by_label("Reported insert delay for Aligned")
                .accesskit_node()
                .description()
                .is_none_or(|description| !description.contains("above the compensation limit"))
        );
        let toggle = "Ignore reported delay for Latent";
        let flag = soundcraft_model::ignore_reported_delay_flag(slow);
        h.get_by_label(toggle).click();
        h.run_steps(2);
        assert!(h.state().engine.session().edit.flag(&flag));
        assert!(h.state().engine.session().edit.delay_compensation);
        h.get_by_label(toggle).click();
        h.run_steps(2);
        assert!(!h.state().engine.session().edit.flag(&flag));
        h.state_mut().run("mix.manual_delay", json!({"track": slow, "samples": -23})).unwrap();
        h.run_steps(2);
        assert!(h.query_by_label("Manual delay offset for Latent in samples").is_some());
        h.get_by_label("Bypass manual delay offset for Latent").click();
        h.run_steps(2);
        assert_eq!(soundcraft_model::manual_delay(&h.state().engine.session().edit, slow), (-23, true));
        h.get_by_label("Bypass manual delay offset for Latent").click();
        h.run_steps(2);
        assert_eq!(soundcraft_model::manual_delay(&h.state().engine.session().edit, slow), (-23, false));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn delay_section_forces_compensation_for_a_single_armed_input() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, Insert, Route, Session};
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        session.edit.delay_compensation = true;
        let live = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Live"));
        let playback = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Backing"));
        let mut pcm = vec![0.0; 1024];
        pcm[48] = 0.125;
        let source = soundcraft_engine::io::add_source(
            &mut session,
            "Generated reference",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Backing impulse", source, 0, 0, 1_024);
        soundcraft_engine::edit::place_clip(&mut session, playback, clip);
        let track = session.track_mut(playback).unwrap();
        track.mixer.pan = vec![1.0];
        let mut insert = Insert::new("compressor");
        insert.params.extend([("ratio".into(), 1.0), ("lookahead".into(), 5.0)]);
        track.mixer.inserts[0] = Some(insert);
        let track = session.track_mut(live).unwrap();
        track.mixer.input = Route::Hardware("In 1".into());
        track.mixer.pan = vec![-1.0];
        track.mixer.input_monitor = true;
        track.mixer.record_arm = true;
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.run("window.mix", json!({})).unwrap();
        app.run("edit.select", json!({"tracks": [live]})).unwrap();
        app.run("view.mix_section", json!({"section": "delay_compensation"})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        let measure = |app: &SoundApp| {
            let (player, mut pump) = soundcraft_playback::Player::callback_fixture(app.engine.session_arc());
            player.update_session(app.engine.session_arc());
            let ring = soundcraft_playback::record::InputRing::new(1, 48_000);
            let mut input = [0.0; 1_025];
            input[48] = 0.375;
            ring.push(&input);
            player.set_input(ring);
            player.play(0, None, None);
            let mut output = [0.0; 2048];
            pump(&mut output);
            [0, 1].map(|channel| output.chunks_exact(2).position(|frame| frame[channel] > 0.01).unwrap())
        };
        h.run_steps(3);
        assert_eq!(measure(h.state()), [48, 288]);
        let command = "Force delay compensation while monitoring Live";
        h.get_by_label(command).click();
        h.run_steps(2);
        assert_eq!(measure(h.state()), [288, 288]);
        let edit = &h.state().engine.session().edit;
        assert!(edit.delay_compensation);
        assert!(!edit.flag(&soundcraft_model::force_monitor_compensation_flag(playback)));
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(measure(h.state()), [48, 288]);
    }

    #[test]
    fn delay_units_convert_readouts_and_enter_equivalent_offsets_without_changing_storage() {
        use egui_kittest::{Harness, kittest::Queryable};
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("session.new", json!({"sample_rate": 48000})).unwrap();
        app.run("window.mix", json!({})).unwrap();
        let track = app.run("track.new", json!({"name": "Latency"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        app.run("view.mix_section", json!({"section": "delay_compensation"})).unwrap();
        app.run("mix.manual_delay", json!({"track": track, "samples": 480})).unwrap();
        app.meter_snapshot.tracks.entry(track).or_default().delay = Some(soundcraft_mix::StripDelay { reported: 480, compensation: 240 });
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(4);
        let reported = "Reported insert delay for Latency";
        let applied = "Applied delay compensation for Latency";
        let offset_ms = "Manual delay offset for Latency in milliseconds";
        assert_eq!(h.get_by_label(reported).value().as_deref(), Some("480 samples"));
        assert_eq!(h.get_by_label("Manual delay offset for Latency in samples").value().as_deref(), Some("480"));
        h.state_mut().run("ui.set", json!({"delay_time_mode": "milliseconds"})).unwrap();
        h.run_steps(2);
        assert_eq!(h.get_by_label(reported).value().as_deref(), Some("10 ms"));
        assert_eq!(h.get_by_label(applied).value().as_deref(), Some("5 ms"));
        assert_eq!(h.get_by_label(offset_ms).value().as_deref(), Some("10 ms"));
        assert_eq!(soundcraft_model::manual_delay(&h.state().engine.session().edit, track), (480, false));

        h.state_mut().run("mix.manual_delay", json!({"track": track, "samples": 0})).unwrap();
        h.run_steps(2);
        h.get_by_label(offset_ms).click();
        h.run_steps(2);
        h.event(Event::Text("10".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(soundcraft_model::manual_delay(&h.state().engine.session().edit, track), (480, false));

        h.state_mut().run("ui.set", json!({"delay_time_mode": "samples"})).unwrap();
        h.run_steps(2);
        assert_eq!(h.get_by_label("Manual delay offset for Latency in samples").value().as_deref(), Some("480"));
    }

    #[test]
    fn console_placement_button_changes_only_its_audio_track() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::console::ConsolePlacement;
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("window.mix", json!({})).unwrap();
        app.run("view.mix_section", json!({"section": "analog_saturation"})).unwrap();
        let a = app.run("track.new", json!({"name": "Selected"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        let b = app.run("track.new", json!({"name": "Neighbor"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Analog Saturation placement for Selected").click();
        h.run_steps(2);
        let edit = &h.state().engine.session().edit;
        assert_eq!(ConsolePlacement::of(edit, a), ConsolePlacement::Post);
        assert_eq!(ConsolePlacement::of(edit, b), ConsolePlacement::Pre);
    }

    #[test]
    fn console_bypass_controls_show_global_and_track_states_independently() {
        use egui::accesskit::Toggled;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("window.mix", json!({})).unwrap();
        app.run("view.mix_section", json!({"section": "analog_saturation"})).unwrap();
        app.run("track.new", json!({"name": "Local"})).unwrap();
        app.run("track.new", json!({"name": "Other"})).unwrap();
        app.run("mix.console_coloration", json!({"enabled": true, "drive": 50})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        let local = "Bypass Analog Saturation for Local";
        let other = "Bypass Analog Saturation for Other";
        let global = "Bypass Analog Saturation";
        h.get_by_label(local).click();
        h.run_steps(2);
        for state in [Toggled::True, Toggled::False, Toggled::True, Toggled::False] {
            h.get_by_label(global).click_accesskit();
            h.run_steps(2);
            assert_eq!(h.get_by_label(global).accesskit_node().toggled(), Some(state));
            assert_eq!(h.get_by_label(local).accesskit_node().toggled(), Some(Toggled::True));
            assert_eq!(h.get_by_label(other).accesskit_node().toggled(), Some(Toggled::False));
        }
    }

    #[test]
    fn saturation_meters_expose_track_values_and_inactive_bypass_to_accessibility() {
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("view.mix_section", json!({"section": "analog_saturation"})).unwrap();
        let quiet = app.run("track.new", json!({"name": "Quiet"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        let loud = app.run("track.new", json!({"name": "Loud"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
        app.run("mix.console_coloration", json!({"enabled": true, "drive": 80})).unwrap();
        let mut snapshot = MeterSnapshot::default();
        snapshot.tracks.entry(quiet).or_default().console_activity = Some(0.0625);
        snapshot.tracks.entry(loud).or_default().console_activity = Some(0.25);
        snapshot.main.console_activity = Some(0.25);

        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            move |ui, (app, snapshot): &mut (SoundApp, MeterSnapshot)| {
                app.logic(ui.ctx());
                if !app.fonts_ready {
                    return;
                }
                super::analog_saturation_controls(app, ui, Some(snapshot));
                ui.horizontal_top(|ui| {
                    super::strip(app, ui, quiet, Some(snapshot), false);
                    super::strip(app, ui, loud, Some(snapshot), false);
                });
            },
            (app, snapshot),
        );
        h.run_steps(2);
        let quiet_meter = "Saturation Activity for Quiet";
        let loud_meter = "Saturation Activity for Loud";
        let main_meter = "Master Saturation Activity";
        assert_eq!(h.get_by_label(quiet_meter).accesskit_node().numeric_value(), Some(6.25));
        assert_eq!(h.get_by_label(loud_meter).accesskit_node().numeric_value(), Some(25.0));
        assert_eq!(h.get_by_label(main_meter).accesskit_node().numeric_value(), Some(25.0));

        h.get_by_label("Bypass Analog Saturation for Loud").click();
        h.run_steps(2);
        assert_eq!(h.get_by_label(loud_meter).accesskit_node().value().as_deref(), Some("Inactive"));
        h.state_mut().1.main.console_activity = Some(0.0625);
        h.run_steps(2);
        assert_eq!(h.get_by_label(main_meter).accesskit_node().numeric_value(), Some(6.25));

        h.get_by_label("Bypass Analog Saturation").click_accesskit();
        h.run_steps(2);
        for label in [quiet_meter, loud_meter, main_meter] {
            let meter = h.get_by_label(label);
            assert_eq!(meter.accesskit_node().value().as_deref(), Some("Inactive"));
            assert_eq!(meter.accesskit_node().numeric_value(), None);
        }
    }

    #[test]
    fn master_strip_has_no_input_selector() {
        assert!(!super::has_input_selector(TrackKind::Master));
        assert!(super::has_input_selector(TrackKind::Audio));
        assert!(super::has_input_selector(TrackKind::Aux));
    }

    #[test]
    fn typed_db_accepts_console_notation_and_clamps() {
        assert_eq!(parse_db("-6 dB"), Some(-6.0));
        assert_eq!(parse_db("+3,5"), Some(3.5));
        assert_eq!(parse_db("off"), Some(-144.0));
        assert_eq!(parse_db("99"), Some(12.0));
        assert_eq!(parse_db("loud"), None);
    }

    #[test]
    fn typed_pan_accepts_percent_console_and_fractional_values() {
        assert_eq!(parse_pan("-50"), Some(-0.5));
        assert_eq!(parse_pan("<35"), Some(-0.35));
        assert_eq!(parse_pan("35>"), Some(0.35));
        assert_eq!(parse_pan("R25"), Some(0.25));
        assert_eq!(parse_pan("0.5"), Some(0.5));
        assert_eq!(parse_pan("center"), None);
    }

    #[test]
    fn send_drags_follow_the_fader_taper_down_to_minus_infinity() {
        assert!((dragged_send_db(0.0, -10.0, false) - 1.44).abs() < 0.01);
        assert!((dragged_send_db(0.0, -10.0, true) - 0.192).abs() < 0.01);
        assert_eq!(dragged_send_db(0.0, 400.0, false), -144.0);
        let up = dragged_send_db(-144.0, -1.0, false);
        assert!(up > -144.0 && up < -100.0, "one point up leaves −∞ gently, got {up}");
        assert_eq!(dragged_send_db(12.0, -50.0, false), 12.0);
    }

    /// Alt-click resets a readout; a click opens its text field, and hiding the widget drops focus so the formatted
    /// display returns.
    #[test]
    fn readouts_reset_on_alt_click_and_drop_a_field_that_lost_focus() {
        let ctx = egui::Context::default();
        let r = Rect::from_min_size(pos2(10.0, 10.0), vec2(40.0, 14.0));
        let click = |mods: Modifiers| {
            let press = |pressed| Event::PointerButton { pos: r.center(), button: PointerButton::Primary, pressed, modifiers: mods };
            vec![Event::ModifiersChanged(mods), Event::PointerMoved(r.center()), press(true), press(false)]
        };
        let mut time = 0.0;
        let mut frame = |events: Vec<Event>, shown: bool| {
            time += 0.5;
            let mut out = (false, None);
            let mut full = ctx.run_ui(egui::RawInput { events, time: Some(time), ..Default::default() }, |ui| {
                if shown {
                    let (resp, value) = editable_readout(
                        ui,
                        r,
                        egui::Id::unique("readout"),
                        Readout { name: "Readout", display: "-3.0", edit_initial: "-3.0", parse: parse_db, reset: 0.0 },
                    );
                    out = (resp.is_some(), value);
                }
            });
            full.textures_delta.clear();
            out
        };
        assert_eq!(frame(vec![], true), (true, None));
        assert_eq!(frame(click(Modifiers::ALT), true), (true, Some(0.0)), "Alt-click resets");
        frame(vec![Event::ModifiersChanged(Modifiers::NONE)], true);
        frame(click(Modifiers::NONE), true);
        assert_eq!(frame(vec![], true), (false, None), "a click opens the text field");
        for _ in 0..3 {
            frame(vec![], false);
        }
        frame(vec![], true);
        assert_eq!(frame(vec![], true), (true, None), "hidden, the field lost focus, so the readout is back");
    }
}

#[test]
fn insert_slots_show_their_own_gain_reduction_and_the_rule_switches_the_track_readout() {
    use egui_kittest::{Harness, kittest::Queryable};
    let _palette = crate::theme::lock_test_palette();
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
    app.run("window.mix", json!({})).unwrap();
    let track = app.run("track.new", json!({"name": "Comp"})).unwrap()["tracks"][0].as_u64().map(TrackId).unwrap();
    app.run("mix.insert", json!({"track": track.0, "slot": 0, "plugin": "compressor"})).unwrap();
    app.run("mix.insert", json!({"track": track.0, "slot": 1, "plugin": "compressor"})).unwrap();
    app.meter_snapshot.tracks.insert(
        track,
        soundcraft_mix::StripMeter {
            peak: [0.4, 0.4],
            peaks: vec![0.4, 0.4],
            gain_reduction_db: 4.0,
            insert_gain_reduction_db: vec![4.0, 5.0],
            combined_gain_reduction_db: 9.0,
            ..soundcraft_mix::StripMeter::default()
        },
    );
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    assert!(h.query_by_label("Main Meter Source").is_some(), "the meter source is visible without opening Analog Saturation");
    let slot_a = h.get_by_label("Insert A for Comp");
    assert!(slot_a.value().is_some_and(|value| value.contains("4 dB gain reduction")), "slot A shows its own reading: {:?}", slot_a.value());
    let slot_b = h.get_by_label("Insert B for Comp");
    assert!(slot_b.value().is_some_and(|value| value.contains("5 dB gain reduction")), "slot B shows its own reading: {:?}", slot_b.value());
    h.get_by_label("Gain reduction for Comp: 4 dB (compressor)").click();
    h.run_steps(2);
    assert!(h.query_by_label("Gain reduction for Comp: 9 dB (combined)").is_some(), "the chosen rule drives the track reading");
}

#[test]
fn the_linked_preamp_gain_widget_commands_the_mock_device_and_keeps_digital_trim() {
    use egui_kittest::{Harness, kittest::Queryable};
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
    app.run("window.mix", json!({})).unwrap();
    app.run("setup.io_inputs", json!({"action":"create","name":"Host Mic","format":"mono","first_channel":0})).unwrap();
    let track = TrackId(app.run("track.new", json!({"name":"Host","format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
    app.run("track.input", json!({"tracks":[track],"input":"Host Mic","create_bus":false})).unwrap();
    app.run("setup.preamp_bindings", json!({"action":"bind","input":"Host Mic","channel":2,"gain_db":12.0})).unwrap();
    app.run("view.mix_section", json!({"section":"mic_preamps"})).unwrap();
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1_280.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.get_by_role_and_label(egui::Role::SpinButton, "Preamp gain (dB)").set_value_accesskit(23.5);
    h.run_steps(3);
    assert_eq!(h.state().engine.preamp_hardware_gain("Mock Preamp", 2), Some(23.5));
    assert_eq!(h.state().engine.session().track(track).unwrap().mixer.trim_db, 0.0, "the linked gain does not move digital trim");

    h.get_by_role_and_label(egui::Role::SpinButton, "Input trim (dB)").set_value_accesskit(-6.0);
    h.run_steps(3);
    assert_eq!(h.state().engine.session().track(track).unwrap().mixer.trim_db, -6.0);
    assert_eq!(h.state().engine.preamp_hardware_gain("Mock Preamp", 2), Some(23.5), "digital trim does not move the hardware");
}

#[cfg(test)]
mod tracking_route_tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, SendSlot};

    #[test]
    fn tracking_dsp_send_and_output_controls_keep_destinations_and_explain_capacity() {
        let mut engine = soundcraft_engine::Engine::default();
        let session = engine.session_mut();
        let dry = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Dry"));
        let wet = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Wet"));
        let primary = session.add_bus("Primary", ChannelFormat::Stereo);
        let extra = session.add_bus("Extra", ChannelFormat::Stereo);
        let room = session.add_bus("Room", ChannelFormat::Stereo);
        soundcraft_model::output_fanout::set(session, dry, &[Route::Bus(primary), Route::Bus(extra)]);
        session.track_mut(wet).unwrap().mixer.sends[0] = Some(SendSlot::new(Route::Bus(room)));
        let mut app = SoundApp::new(engine, None, Services::default());
        app.meter_snapshot.tracks.entry(dry).or_default().tracking_dsp_routes.outputs = Some(vec![Route::Bus(extra)].into());
        app.meter_snapshot.tracks.entry(wet).or_default().tracking_dsp_routes.sends[0] = true;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(450.0, 260.0))
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    let session = app.engine.session_arc();
                    output_selector(app, ui, session.track(dry).unwrap(), vec2(130.0, 20.0));
                    let (r, _) = ui.allocate_exact_size(vec2(130.0, 24.0), Sense::hover());
                    sends::send_slot(app, ui, session.track(wet).unwrap(), 0, r);
                },
                app,
            );
        h.run_steps(3);
        let inaccessible = "DSP capacity unavailable. Assignment deactivated.";
        let output = h.get_by_label("Output for Dry").value().unwrap();
        assert_eq!(output, format!("Primary +1 · {inaccessible} · Extra"));
        let send = h.get_by_label("Send A for Wet").value().unwrap();
        assert_eq!(send, format!("Room · {inaccessible}"));

        for id in [dry, wet] {
            h.state_mut().meter_snapshot.tracks.get_mut(&id).unwrap().tracking_dsp_routes = Default::default();
        }
        h.run_steps(2);
        assert_eq!(h.get_by_label("Output for Dry").value().as_deref(), Some("Primary +1"));
        assert_eq!(h.get_by_label("Send A for Wet").value().as_deref(), Some("Room"));
    }
}
