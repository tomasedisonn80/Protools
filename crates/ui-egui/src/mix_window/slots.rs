use super::plugin_menu::{instrument_menu, plugin_info, plugin_menu};
use super::{Align2, Color32, Rect, Sense, SoundApp, Stroke, Tokens, Track, Ui, bold, groove, json, pos2, raised_key, shade, vec2};

/// An instrument track's INSTRUMENT row: click opens a hosted instrument's plugin window,
/// right-click (or click, when none is set) picks another instrument. A built-in's parameters
/// open from that menu. Dropping an audio file on it loads the sampler.
pub(crate) fn instrument_slot(app: &mut SoundApp, ui: &mut Ui, track: &Track, r: Rect) {
    let t = Tokens::current();
    let (id, slot) = (track.id, soundcraft_mix::INSTRUMENT_SLOT);
    let ins = track.instrument.as_ref();
    let info = ins.and_then(|i| plugin_info(&i.plugin));
    let resp = ui.interact(r, ui.scope_id().with(("instrument", id.0)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::localized_format!("Instrument for {}", track.name)));
    match info {
        Some(info) => used_slot(ui.painter(), r, t.slot_face, Mark::Dot, info.short_name, t.text, None),
        None => empty_slot(ui.painter(), r, resp.hovered(), Mark::Dot),
    }
    let hosted = ins.is_some_and(|i| soundcraft_mix::is_third_party(&i.plugin));
    if resp.clicked() && hosted && !app.ui.plugin_windows.contains(&(id, slot)) {
        app.ui.plugin_windows.push((id, slot));
    }
    let menu_resp =
        if hosted { resp.clone().on_hover_text(crate::localization::text("Click: open instrument · right-click: change")) } else { resp.clone() };
    let popup = if hosted { egui::Popup::context_menu(&menu_resp) } else { egui::Popup::menu(&menu_resp) };
    let popup = popup.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    popup.show(|ui| instrument_menu(app, ui, id));
    crate::sampler_window::drop_target(app, ui.ctx(), r, id);
}

/// What a plugin slot shows at its left: a dot for inserts, the send's letter, or an arrow for
/// a send on a short track.
#[derive(Clone, Copy)]
pub(super) enum Mark {
    Dot,
    Letter(char),
    Arrow,
}

/// Slots narrower than this are a short track's squares: a mark, no name.
pub(super) const COMPACT_SLOT: f32 = 30.0;

const NAME_SIZE: f32 = 9.5;

fn draw_mark(p: &egui::Painter, r: Rect, mark: Mark, color: Color32) {
    let at = r.min + vec2(4.75, 4.75);
    match mark {
        Mark::Dot => {
            p.circle_filled(at, 2.0, color);
        }
        Mark::Letter(l) => {
            p.text(pos2(r.min.x + 2.5, r.center().y), Align2::LEFT_CENTER, l, bold(NAME_SIZE), color);
        }
        Mark::Arrow => {
            let at = at + vec2(0.0, 0.5);
            p.rect_filled(Rect::from_min_max(at + vec2(-2.5, -1.5), at + vec2(0.0, 1.5)), 0.0, color);
            p.add(egui::Shape::convex_polygon(vec![at + vec2(-0.5, -3.5), at + vec2(2.75, 0.0), at + vec2(-0.5, 3.5)], color, Stroke::NONE));
        }
    }
}

pub(super) fn empty_slot(p: &egui::Painter, r: Rect, hovered: bool, mark: Mark) {
    let t = Tokens::current();
    p.rect_filled(r, 2.0, if hovered { shade(t.slot_empty, 0.06) } else { t.slot_empty });
    let color = if matches!(mark, Mark::Letter(_)) { t.slot_mark.lerp_to_gamma(t.text, 0.55) } else { t.slot_mark };
    draw_mark(p, r, mark, color);
}

pub(super) struct SendSlotFace {
    pub level: f32,
    pub pre_fader: bool,
    pub active: bool,
}

/// Paint the mode at the right edge of the label area and return the space it takes.
fn draw_send_status(p: &egui::Painter, r: Rect, send: &SendSlotFace, compact: bool) -> f32 {
    let t = Tokens::current();
    let text = if !send.active {
        "OFF"
    } else if send.pre_fader {
        "PRE"
    } else {
        "POST"
    };
    let label = crate::localization::text(text);
    let color = if send.active && send.pre_fader { t.accent } else { t.text_dim };
    let galley = p.layout_no_wrap(label.to_owned(), bold(if compact { 6.5 } else { 7.5 }), color);
    let size = galley.size();
    let y = if compact { r.max.y - size.y - 1.0 } else { r.center().y - size.y * 0.5 };
    p.with_clip_rect(r).galley(pos2(r.max.x - size.x - 1.0, y), galley, color);
    size.x + 3.0
}

/// A used slot, a button a point bigger than the empty cell: the mark, a groove, the name
/// centred, and for sends a level box at the right. It doesn't brighten on hover, which would
/// cost its name contrast.
pub(super) fn used_slot(p: &egui::Painter, r: Rect, faces: [Color32; 2], mark: Mark, name: &str, color: Color32, send: Option<SendSlotFace>) {
    let t = Tokens::current();
    let outer = r.expand(1.0);
    let top = raised_key(p, outer, faces, false);
    draw_mark(p, r, mark, if matches!(mark, Mark::Dot) { t.slot_mark.lerp_to_gamma(color, 0.35) } else { color });
    if r.width() < COMPACT_SLOT {
        if let Some(send) = send {
            draw_send_status(p, r, &send, true);
        }
        return;
    }
    let groove_x = r.min.x + 10.5;
    groove(p, groove_x, r.y_range(), top);
    let mut text = r.with_min_x(groove_x + 1.5);
    if let Some(send) = send {
        let well = level_icon(r);
        p.rect_filled(well, 1.0, Color32::BLACK);
        let inner = well.shrink(1.0);
        p.rect_filled(inner, 0.0, Color32::from_rgb(36, 38, 8));
        p.rect_filled(inner.with_min_y(inner.max.y - inner.height() * send.level.clamp(0.0, 1.0)), 0.0, Color32::from_rgb(51, 49, 11));
        text.max.x = well.min.x - 1.0;
        text.max.x = (text.max.x - draw_send_status(p, text, &send, false)).max(text.min.x);
    }
    let g = p.layout_no_wrap(name.to_string(), bold(NAME_SIZE), color);
    let x = if g.size().x <= text.width() { text.center().x - g.size().x / 2.0 } else { text.min.x + 1.0 };
    p.with_clip_rect(text).galley(pos2(x, text.center().y - g.size().y / 2.0), g, color);
}

/// A used send's level icon: the small fader at the right of its slot.
pub(super) fn level_icon(r: Rect) -> Rect {
    let outer = r.expand(1.0);
    Rect::from_min_max(pos2(outer.max.x - 9.0, outer.min.y + 2.0), pos2(outer.max.x - 4.0, outer.max.y - 2.0))
}

/// Draw one insert slot. Clicking a filled slot opens its plugin window; Cmd/Ctrl-click toggles bypass.
pub(crate) fn insert_slot(app: &mut SoundApp, ui: &mut Ui, track: &Track, slot: usize, r: Rect) {
    let t = Tokens::current();
    let id = track.id;
    let ins = track.mixer.inserts.get(slot).cloned().flatten();
    use soundcraft_mix::tracking_dsp::InsertStatus;
    let state = app.meter_snapshot.tracks.get(&id).and_then(|meter| meter.tracking_dsp_inserts.get(slot)).copied().unwrap_or_default();
    let (badge, status, mark) = match state {
        InsertStatus::Host => ("", "", Mark::Dot),
        InsertStatus::Direct => ("DSP", "DSP active from track mode", Mark::Letter('D')),
        InsertStatus::Inherited => ("DSP+", "DSP active from upstream routing", Mark::Letter('A')),
        InsertStatus::Capacity => ("DSP!", "DSP capacity unavailable. Insert bypassed.", Mark::Letter('!')),
    };
    let external = ins.as_ref().and_then(soundcraft_model::hardware_insert::Ports::of);
    let ready = app.meter_snapshot.tracks.get(&id).and_then(|meter| meter.hardware_insert).is_some_and(|(index, ready)| index == slot && ready);
    let status = if external.is_some() {
        match ins.as_ref() {
            Some(insert) if insert.bypass || !insert.active => crate::localization::text("Hardware Insert Bypassed"),
            _ if ready => crate::localization::text("Hardware Loop Active"),
            _ => crate::localization::text("Hardware Loop Unavailable"),
        }
    } else {
        crate::localization::text(status)
    };
    let gr = app.meter_snapshot.tracks.get(&id).and_then(|meter| meter.insert_gain_reduction_db.get(slot)).copied().unwrap_or(0.0).max(0.0);
    let session = app.engine.session();
    let cached_slot = soundcraft_model::freeze::cache(session, track).is_some_and(|cache| cache.covers(slot) && session.pool.contains(cache.source));
    let resp = ui.interact(r, ui.scope_id().with(("ins", id.0, slot)), Sense::click());
    resp.widget_info(|| {
        let label = crate::localized_format!("Insert {} for {}", (b'A' + slot as u8) as char, track.name);
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, true, label);
        let mut value = ins.as_ref().filter(|insert| !insert.preset.is_empty()).map(|insert| insert.preset.clone()).unwrap_or_default();
        if let Some(ports) = external {
            value = crate::localized_format!("Send {} · Return {} · {} samples", ports.send + 1, ports.input + 1, ports.latency);
        }
        if gr > 0.1 {
            value = if value.is_empty() { format!("-{gr:.0} dB gain reduction") } else { format!("{value} · -{gr:.0} dB gain reduction") };
        }
        if !status.is_empty() {
            if !value.is_empty() {
                value.push_str(" · ");
            }
            value.push_str(status);
        }
        info.current_text_value = (!value.is_empty()).then_some(value);
        info
    });
    let info = ins.as_ref().and_then(|i| plugin_info(&i.plugin));
    let name = if external.is_some() {
        crate::localization::text("Hardware Insert")
    } else {
        ins.as_ref().map(|i| info.map_or(i.plugin.as_str(), |p| p.short_name)).unwrap_or_default()
    };
    if gr > 0.1 {
        // A thin bar at the foot of the slot, wide enough to read against the face.
        let width = (r.width() - 4.0) * (gr / 20.0).clamp(0.08, 1.0);
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(r.min.x + 2.0, r.max.y - 3.0), pos2(r.min.x + 2.0 + width, r.max.y - 1.0)),
            0.0,
            t.meter_yellow,
        );
    }
    match &ins {
        None => empty_slot(ui.painter(), r, resp.hovered(), Mark::Dot),
        Some(i) => {
            let faces = if i.bypass || !i.active || cached_slot || state == InsertStatus::Capacity { t.slot_bypassed } else { t.slot_face };
            let color = if info.is_some() || ready { t.text } else { t.text_dim };
            let visible = if badge.is_empty() { std::borrow::Cow::Borrowed(name) } else { std::borrow::Cow::Owned(format!("{badge} {name}")) };
            used_slot(ui.painter(), r, faces, mark, &visible, color, None);
        }
    }
    if resp.clicked() && ins.is_some() && !cached_slot {
        if ui.input(|i| i.modifiers.command) {
            let _ = app.run("mix.insert_bypass", json!({"track": id.0, "slot": slot}));
        } else if external.is_none() && !app.ui.plugin_windows.contains(&(id, slot)) {
            app.ui.plugin_windows.push((id, slot));
        }
    }
    let cmd = if ui.ctx().os().is_mac() { "⌘" } else { "Ctrl+" };
    let tip = if cached_slot {
        crate::localization::text("Frozen Insert").to_owned()
    } else if external.is_some() {
        crate::localization::text("Right-click to configure the hardware loop").to_owned()
    } else {
        format!("{name}: click to open · {cmd}click to bypass · right-click to change")
    };
    let tip = if status.is_empty() { tip } else { format!("{status}\n{tip}") };
    let menu_resp = if ins.is_none() { resp.clone() } else { resp.clone().on_hover_text(tip) };
    let popup = if ins.is_none() { egui::Popup::menu(&menu_resp) } else { egui::Popup::context_menu(&menu_resp) };
    let popup = popup.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    popup.show(|ui| plugin_menu(app, ui, id, slot, ins.is_some()));
}

#[cfg(test)]
mod tracking_dsp_tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_mix::{StripMeter, tracking_dsp::InsertStatus};
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};

    #[test]
    fn tracking_dsp_mixer_insert_exposes_direct_inherited_and_capacity_reasons() {
        let mut engine = Engine::default();
        let mut app_meters = Vec::new();
        for (name, state) in [("Armed", InsertStatus::Direct), ("Return", InsertStatus::Inherited), ("Waiting", InsertStatus::Capacity)] {
            let id = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
            engine.session_mut().track_mut(id).unwrap().mixer.inserts[0] = Some(Insert::new("gain"));
            let mut meter = StripMeter::default();
            meter.tracking_dsp_inserts[0] = state;
            app_meters.push((id, meter));
        }
        let ids: Vec<_> = app_meters.iter().map(|(id, _)| *id).collect();
        let waiting = ids[2];
        let mut app = SoundApp::new(engine, None, Services::default());
        app.meter_snapshot.tracks.extend(app_meters);
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(480.0, 200.0))
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    let session = app.engine.session_arc();
                    for &id in &ids {
                        let (rect, _) = ui.allocate_exact_size(vec2(130.0, 20.0), Sense::hover());
                        super::insert_slot(app, ui, session.track(id).unwrap(), 0, rect);
                    }
                },
                app,
            );
        h.run_steps(3);
        for (label, differs_by) in [
            ("Insert A for Armed", "DSP active from track mode"),
            ("Insert A for Return", "DSP active from upstream routing"),
            ("Insert A for Waiting", "DSP capacity unavailable. Insert bypassed."),
        ] {
            let value = h.get_by_label(label).value();
            assert!(value.as_deref().is_some_and(|value| value.ends_with(differs_by)), "{label}: {value:?}");
        }
        h.state_mut().meter_snapshot.tracks.get_mut(&waiting).unwrap().tracking_dsp_inserts[0] = InsertStatus::Inherited;
        h.run_steps(2);
        let value = h.get_by_label("Insert A for Waiting").value();
        assert!(value.as_deref().is_some_and(|value| value.ends_with("DSP active from upstream routing")), "{value:?}");
    }
}

#[cfg(test)]
mod hardware_insert_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn hardware_insert_slot_reports_saved_ports_latency_and_availability() {
        let mut engine = crate::Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("External vocal"));
        engine.execute("mix.hardware_insert", &json!({"track":track,"slot":0,"send":3,"return":1,"latency":137})).unwrap();
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        app.meter_snapshot.tracks.entry(track).or_default().hardware_insert = Some((0, true));
        let mut h = Harness::builder()
            .with_size(vec2(380.0, 200.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    let session = app.engine.session_arc();
                    let (rect, _) = ui.allocate_exact_size(vec2(135.0, 20.0), Sense::hover());
                    insert_slot(app, ui, session.track(track).unwrap(), 0, rect);
                },
                app,
            );
        h.run_steps(3);
        assert_eq!(h.get_by_label("Insert A for External vocal").value().as_deref(), Some("Send 3 · Return 1 · 137 samples · Hardware Loop Active"));
        h.state_mut().meter_snapshot.tracks.get_mut(&track).unwrap().hardware_insert = Some((0, false));
        h.run_steps(2);
        assert_eq!(
            h.get_by_label("Insert A for External vocal").value().as_deref(),
            Some("Send 3 · Return 1 · 137 samples · Hardware Loop Unavailable")
        );
    }
}
