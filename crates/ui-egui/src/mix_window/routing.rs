use super::plugin_menu::{MenuSearch, menu_row_named};
use super::{Route, SoundApp, Track, TrackId, Ui, json};

pub(crate) fn route_name(app: &SoundApp, r: &Route) -> String {
    match r {
        Route::None => crate::localization::text("no output").to_string(),
        Route::Main => app.engine.session().outputs.first().map_or_else(|| crate::localization::text("Out 1-2").to_string(), |o| o.name.clone()),
        Route::Bus(b) => app.engine.session().bus(*b).map_or_else(|| "bus?".into(), |b| b.name.clone()),
        Route::Hardware(h) => h.clone(),
        // Input-side only: a multi-out instrument's auxiliary bus picked as a track input
        // (craft-libs scraft-format). Named by its track and output number.
        Route::Instrument { track, bus } => {
            let name = app.engine.session().track(*track).map_or_else(|| "?".into(), |t| t.name.clone());
            format!("{name} — Out {}", u16::from(*bus) + 1)
        }
    }
}

pub(crate) fn paint_route_color(app: &SoundApp, ui: &Ui, rect: egui::Rect, route: &Route) {
    if let Some([r, g, b]) = soundcraft_model::route_color::for_route(app.engine.session(), route) {
        let marker = egui::Rect::from_min_size(rect.min + egui::vec2(1.0, 2.0), egui::vec2(2.0, (rect.height() - 4.0).max(1.0)));
        ui.painter().rect_filled(marker, 1.0, egui::Color32::from_rgb(r, g, b));
    }
}

pub(super) fn route_menu_row(ui: &mut Ui, highlighted: bool, label: &str, name: &str, color: Option<[u8; 3]>) -> bool {
    if let Some([r, g, b]) = color {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 2.0, egui::Color32::from_rgb(r, g, b));
            menu_row_named(ui, highlighted, label, name)
        })
        .inner
    } else {
        menu_row_named(ui, highlighted, label, name)
    }
}

pub(crate) fn output_name(app: &SoundApp, track: &Track) -> String {
    let session = app.engine.session();
    let mut routes = soundcraft_model::output_fanout::routes(session, track);
    let name = route_name(app, &routes.next().unwrap_or_else(|| track.mixer.output.clone()));
    let count = routes.count();
    let name = if count == 0 { name } else { crate::localized_format!("{} +{}", name, count) };
    if soundcraft_model::supports_output_deactivation(track) && app.engine.session().edit.flag(&soundcraft_model::inactive_output_flag(track.id)) {
        crate::localized_format!("{} (inactive)", name)
    } else {
        name
    }
}

/// Names of exactly the denied bindings, including when the primary output still works.
pub(super) fn output_dsp_failure(app: &SoundApp, id: TrackId) -> Option<String> {
    let failed = app.meter_snapshot.tracks.get(&id)?.tracking_dsp_routes.outputs.as_deref()?;
    let targets = failed.iter().map(|route| route_name(app, route)).collect::<Vec<_>>().join(", ");
    let reason = crate::localization::text("DSP capacity unavailable. Assignment deactivated.");
    Some(format!("{reason} · {targets}"))
}

/// Meter the route's summed destination rather than the source strip.
pub(super) fn destination_meter(app: &SoundApp, ui: &mut Ui, route: &Route, label: &str) {
    let meter = match route {
        Route::Bus(id) => app.meter_snapshot.busses.get(id),
        Route::Main => Some(&app.meter_snapshot.main),
        _ => return,
    };
    let peak = if app.meters_live() { meter.map_or(0.0, |meter| meter.peaks.iter().copied().fold(0.0_f32, f32::max)) } else { 0.0 };
    let db = crate::widgets::db_text(soundcraft_dsp::gain_to_db(peak));
    let value = crate::localized_format!("{} dBFS", db);
    let text = crate::localized_format!("Destination peak {}", value);
    let width = ui.available_width();
    let resp = ui.add(egui::ProgressBar::new(crate::widgets::level_pos(peak)).desired_width(width).text(text));
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Meter, true, label);
        info.current_text_value = Some(value.clone());
        info
    });
}

/// The input selector's text on a MIDI or instrument track.
pub(crate) fn midi_input_name(app: &SoundApp, track: &Track) -> String {
    if let Some(alias) = soundcraft_engine::cmd::midi_studio_input_alias(app.engine.session(), track.id) {
        return alias;
    }
    let input = soundcraft_model::MidiInput::of(&track.mixer.input);
    if input.device.is_none() && input.channel.is_none() { crate::localization::text("All MIDI").to_string() } else { input.label() }
}

/// The MIDI input menu of a MIDI or instrument track: a device (or all) and a channel (or all).
pub(crate) fn midi_input_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId) {
    if midi_profiles_menu(app, ui, id) {
        return;
    }
    let Some(route) = app.engine.session().track(id).map(|t| t.mixer.input.clone()) else { return };
    let now = soundcraft_model::MidiInput::of(&route);
    let (device, channel) = (now.device.map(str::to_string), now.channel);
    let mut pick: Option<(Option<String>, Option<u8>)> = None;
    let mut devices: Vec<(String, bool)> =
        app.midi_inputs.as_ref().map(|m| m.ports().iter().filter(|p| p.enabled).map(|p| (p.name.clone(), p.open)).collect()).unwrap_or_default();
    // A device the track listens to stays in the list while it is unplugged.
    if let Some(d) = &device
        && !devices.iter().any(|(n, _)| n == d)
    {
        devices.push((d.clone(), false));
    }
    ui.strong(crate::localization::text("MIDI input"));
    if ui.selectable_label(device.is_none(), crate::localization::text("All devices")).clicked() {
        pick = Some((None, channel));
    }
    for (name, open) in &devices {
        let text = if *open { name.clone() } else { crate::localized_format!("{name} (not connected)", name = name) };
        if ui.selectable_label(device.as_deref() == Some(name.as_str()), text).clicked() {
            pick = Some((Some(name.clone()), channel));
        }
    }
    if devices.is_empty() {
        ui.weak(crate::localization::text("No MIDI input device found"));
    }
    ui.separator();
    ui.strong(crate::localization::text("Channel"));
    egui::Grid::new(("midi-channel", id.0)).spacing(egui::vec2(2.0, 2.0)).show(ui, |ui| {
        if ui.selectable_label(channel.is_none(), crate::localization::text("All")).clicked() {
            pick = Some((device.clone(), None));
        }
        ui.end_row();
        for ch in 0..16u8 {
            if ui.selectable_label(channel == Some(ch), format!("{:>2}", ch + 1)).clicked() {
                pick = Some((device.clone(), Some(ch)));
            }
            if ch % 8 == 7 {
                ui.end_row();
            }
        }
    });
    if let Some((device, channel)) = pick {
        let input = match (soundcraft_model::MidiInput { device: device.as_deref(), channel }).route() {
            Route::Hardware(h) => h,
            _ => "none".to_string(),
        };
        let _ = app.run("track.input", json!({"track": id.0, "input": input}));
    }
}

fn midi_profiles_menu(app: &mut SoundApp, ui: &mut Ui, track: TrackId) -> bool {
    let profiles = soundcraft_engine::cmd::midi_studio_profiles(app.engine.session());
    if profiles.is_empty() {
        return false;
    }
    let current = soundcraft_engine::cmd::midi_studio_input_alias(app.engine.session(), track);
    ui.strong(crate::localization::text("MIDI Input Profiles"));
    for profile in profiles {
        if ui.selectable_label(current.as_deref() == Some(&profile.alias), &profile.alias).clicked() {
            let _ = app.run("track.midi_studio_input", json!({"track": track, "alias": profile.alias}));
            ui.close();
            return true;
        }
    }
    ui.separator();
    false
}

pub(crate) fn input_name(app: &SoundApp, track: &Track) -> String {
    if track.kind.is_midi() {
        midi_input_name(app, track)
    } else if track.mixer.input == Route::None {
        crate::localization::text("no input").to_string()
    } else {
        let session = app.engine.session();
        let name = if soundcraft_model::renderer_returns::is_return(&track.mixer.input) {
            soundcraft_model::renderer_returns::selected(session, &track.mixer.input).map_or_else(
                || crate::localization::text("Renderer Return Unavailable").to_owned(),
                crate::panels::extra_windows::renderer_returns::label_for,
            )
        } else {
            route_name(app, &track.mixer.input)
        };
        if soundcraft_model::supports_input_deactivation(track) && app.engine.session().edit.flag(&soundcraft_model::inactive_input_flag(track.id)) {
            crate::localized_format!("{} (inactive)", name)
        } else {
            name
        }
    }
}

/// The input or output menu under `resp`. It closes only on a click outside, so its bus search
/// field can be typed in.
pub(crate) fn route_popup(app: &mut SoundApp, resp: &egui::Response, id: TrackId, input: bool) {
    // The input of a MIDI or instrument track is a MIDI device and channel.
    let midi = input && app.engine.session().track(id).is_some_and(|t| t.kind.is_midi());
    egui::Popup::menu(resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        if midi {
            midi_input_menu(app, ui, id);
        } else {
            if !input && let Some(reason) = output_dsp_failure(app, id) {
                ui.colored_label(super::Tokens::current().mute, reason);
            }
            route_menu(app, ui, resp.id, id, input);
        }
    });
}

fn toggle_assignment(app: &mut SoundApp, ui: &mut Ui, id: TrackId, input: bool) -> bool {
    use soundcraft_model::{inactive_input_flag, inactive_output_flag, supports_input_deactivation, supports_output_deactivation};

    let supports = if input { supports_input_deactivation } else { supports_output_deactivation };
    if !app.engine.session().track(id).is_some_and(supports) {
        return false;
    }
    let flag = if input { inactive_input_flag(id) } else { inactive_output_flag(id) };
    let inactive = app.engine.session().edit.flag(&flag);
    let label = crate::localization::text(match (input, inactive) {
        (true, true) => "Activate Input Assignment",
        (true, false) => "Deactivate Input Assignment",
        (false, true) => "Activate Output Assignment",
        (false, false) => "Deactivate Output Assignment",
    });
    if !ui.button(label).clicked() {
        return false;
    }
    let command = if input { "track.input_active" } else { "track.output_active" };
    let _ = app.run(command, json!({"track": id, "active": inactive}));
    true
}

fn direct_outputs_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId) {
    use soundcraft_model::output_fanout;
    let session = app.engine.session_arc();
    let Some(track) = session.track(id).filter(|track| output_fanout::supports(track)) else { return };
    ui.menu_button(crate::localization::text("Direct Output Assignments"), |ui| {
        let mut assigned: Vec<_> = output_fanout::routes(&session, track).collect();
        let mut changed = false;
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for route in std::iter::once(Route::Main).chain(session.busses.iter().map(|bus| Route::Bus(bus.id))) {
                let mut on = assigned.contains(&route);
                if ui.checkbox(&mut on, route_name(app, &route)).changed() {
                    if on {
                        assigned.push(route);
                    } else {
                        assigned.retain(|assignment| *assignment != route);
                    }
                    changed = true;
                }
            }
        });
        if changed {
            let args: Vec<_> = assigned
                .into_iter()
                .filter_map(|route| match route {
                    Route::Main => Some(json!("main")),
                    Route::Bus(id) => Some(json!(id)),
                    _ => None,
                })
                .collect();
            let _ = app.run("track.output_assignments", json!({"track": id, "outputs": args}));
        }
    });
}

fn choose_renderer_return(app: &mut SoundApp, ui: &mut Ui, id: TrackId, search: &MenuSearch) -> bool {
    use soundcraft_model::renderer_returns as returns;
    let session = app.engine.session_arc();
    let Some(track) = session.track(id).filter(|track| track.kind == soundcraft_model::TrackKind::Audio) else { return false };
    let matching = returns::feeds(&session.edit).filter(|feed| feed.format == track.format && search.matches(feed.name)).collect::<Vec<_>>();
    if !matching.is_empty() {
        ui.strong(crate::localization::text("Renderer Return Feeds"));
        for feed in matching {
            let name = crate::panels::extra_windows::renderer_returns::label_for(feed);
            if ui.selectable_label(returns::id(&track.mixer.input) == Some(feed.id), name).clicked() {
                let _ = app.run("mix.renderer_return_input", json!({"track":id,"id":feed.id}));
                ui.close();
                return true;
            }
        }
        ui.separator();
    }
    false
}

/// Input or output menu: no route and buses on both, plus the main output and every output path
/// (outputs) or inputs 1-8 (inputs). Its search field takes typing at once and finds any of them,
/// not just the buses. Output destinations follow the saved route-menu organization, so the same
/// names resolve whether the menu groups by type, width or both.
fn route_menu(app: &mut SoundApp, ui: &mut Ui, selector: egui::Id, id: TrackId, input: bool) {
    if toggle_assignment(app, ui, id, input) {
        ui.close();
        return;
    }
    let key = if input { "input" } else { "output" };
    let cmd = if input { "track.input" } else { "track.output" };
    let hint = crate::localization::text(if input { "Search inputs…" } else { "Search outputs…" });
    let current = app.engine.session().track(id).map(|track| if input { &track.mixer.input } else { &track.mixer.output });
    let bounce_source = match current {
        Some(Route::Main) if !input => Some(None),
        Some(Route::Bus(bus)) if app.engine.session().bus(*bus).is_some() => Some(Some(*bus)),
        _ => None,
    };
    if let Some(source) = bounce_source
        && ui.button(crate::localization::text("Bounce this path…")).clicked()
    {
        app.dialogs.open_bounce(&app.engine, source);
        ui.close();
        return;
    }
    if let Some(Route::Bus(bus)) = current
        && let Some(bus) = app.engine.session().bus(*bus)
    {
        if ui.button(crate::localization::text("Rename bus…")).clicked() {
            app.dialogs.open_rename_bus(bus.id, &bus.name);
            ui.close();
            return;
        }
        if ui.button(crate::localized_format!("Show tracks using {}", bus.name)).clicked() {
            let _ = app.run("view.bus_users", json!({"bus": bus.id.0}));
            ui.close();
            return;
        }
    }
    if !input {
        direct_outputs_menu(app, ui, id);
    }
    let search = MenuSearch::show(ui, selector.with(("route-search", id.0, input)), hint);
    if input && choose_renderer_return(app, ui, id, &search) {
        return;
    }
    let menu = if input { None } else { app.run("setup.io_route_menu", json!({})).ok() };
    let order = menu.as_ref().and_then(|report| report["order"].as_str()).unwrap_or("type").to_string();
    let named_inputs: Vec<(String, u64)> = if input {
        app.run("setup.io_inputs", json!({"action": "list"}))
            .ok()
            .and_then(|report| report["paths"].as_array().cloned())
            .into_iter()
            .flatten()
            .filter_map(|path| Some((path["name"].as_str()?.to_string(), path["channels"].as_u64().unwrap_or(1))))
            .collect()
    } else {
        Vec::new()
    };
    let session = app.engine.session();
    let colors = |route| soundcraft_model::route_color::for_route(session, &route);
    let bus_count = session.busses.len();
    let bus_names: Vec<String> = session.busses.iter().map(|bus| bus.name.clone()).collect();
    let no_route = crate::localization::text(if input { "no input" } else { "no output" }).to_string();
    let mut fixed = vec![(no_route.clone(), "none".to_string(), None, no_route)];
    if input {
        fixed.extend((1..=8).map(|i| {
            let name = crate::localized_format!("In {}", i);
            (name.clone(), format!("In {i}"), None, name)
        }));
        for (name, detail) in &named_inputs {
            if fixed.iter().any(|(_, value, _, _)| value == name) {
                continue;
            }
            let label = crate::localized_format!("{} · {} ch", name, detail);
            fixed.push((label, name.clone(), None, name.clone()));
        }
    }
    // Output menus list exactly the destinations the engine reports, in the saved organization.
    // Input menus keep their input pairs and busses.
    let destinations: Vec<(String, String, Option<[u8; 3]>, String)> = match &menu {
        Some(report) => report["destinations"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|destination| {
                        let name = destination["name"].as_str()?;
                        let kind = destination["kind"].as_str().unwrap_or("output");
                        let value = if kind == "main" { "main".to_string() } else { name.to_string() };
                        let color = match kind {
                            "main" => colors(Route::Main),
                            "bus" => session.bus_by_name(name).and_then(|bus| colors(Route::Bus(bus.id))),
                            _ => colors(Route::Hardware(name.to_string())),
                        };
                        let format = destination["format"].as_str().unwrap_or_default();
                        let label = if format.is_empty() { name.to_string() } else { format!("{name} · {format}") };
                        Some((label, value, color, name.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        None => session.busses.iter().map(|bus| (bus.name.clone(), bus.name.clone(), colors(Route::Bus(bus.id)), bus.name.clone())).collect(),
    };
    if search.typing() {
        let visible: Vec<_> = fixed
            .iter()
            .map(|route| (route, input && route.1 != "none"))
            .chain(destinations.iter().map(|route| (route, false)))
            .filter(|((label, _, _, _), _)| search.matches(label))
            .collect();
        let picked = search.rows(ui, visible.len(), 420.0, |ui, i, highlighted| {
            visible.get(i).is_some_and(|((label, _, color, name), _)| route_menu_row(ui, highlighted, label, name, *color))
        });
        if let Some(((_, value, _, _), hardware)) = picked.and_then(|i| visible.get(i)) {
            let _ = app.run(cmd, json!({"track": id.0, key: value, "hardware":hardware}));
            ui.close();
        }
        return;
    }
    for (label, value, color, name) in &fixed {
        if route_menu_row(ui, false, label, name, *color) {
            let _ = app.run(cmd, json!({"track": id.0, key: value, "hardware":input && value != "none"}));
            ui.close();
        }
    }
    ui.separator();
    ui.strong(crate::localization::text("Destinations"));
    if let Some((_, value, _, _)) = search
        .rows(ui, destinations.len(), 420.0, |ui, i, highlighted| {
            destinations.get(i).is_some_and(|(label, _, color, name)| route_menu_row(ui, highlighted, label, name, *color))
        })
        .and_then(|i| destinations.get(i))
    {
        let _ = app.run(cmd, json!({"track": id.0, key: value}));
        ui.close();
    }
    if !input {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(crate::localization::text("Organize by"));
            for (mode, label) in [("type", "Type"), ("width", "Width"), ("type_width", "Type then Width"), ("width_type", "Width then Type")] {
                if ui.selectable_label(order == mode, crate::localization::text(label)).clicked() {
                    let _ = app.run("setup.io_route_menu_order", json!({"order": mode}));
                }
            }
        });
    }
    if ui.button(crate::localization::text("new bus...")).clicked() {
        let mut n = bus_count + 1;
        while bus_names.iter().any(|name| *name == format!("Bus {n}")) || app.engine.session().track_by_name(&format!("Bus {n}")).is_some() {
            n += 1;
        }
        let _ = app.run(cmd, json!({"track": id.0, key: format!("Bus {n}")}));
        ui.close();
    }
    if !input
        && app.engine.session().track(id).is_some_and(|track| track.kind.is_audio_path() && track.kind != soundcraft_model::TrackKind::Master)
        && ui.button(crate::localization::text("Create Aux from Preset…")).clicked()
    {
        app.dialogs.open_preset_receiver(id);
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::input_name;
    use crate::{Services, SoundApp};
    use serde_json::json;

    #[test]
    fn stereo_track_defaults_to_a_stereo_input_pair() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"format": "stereo"})).unwrap();
        let track = &app.engine.session().tracks[0];

        assert_eq!(input_name(&app, track), "In 1-2");
    }

    #[test]
    fn the_auxiliary_input_row_selects_the_hardware_path_even_with_a_same_named_bus() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"name":"Test input","format":"stereo"})).unwrap();
        let id = app.engine.session().tracks[0].id;
        app.run("setup.io_auxiliary_routes", json!({"input":"Loop Duplex","output":"Loop Duplex"})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .build_ui_state(|ui, app| super::route_menu(app, ui, egui::Id::unique("test_auxiliary_input"), id, true), app);
        h.run_steps(2);
        // The hardware input rows precede the bus destinations and both have the same device name.
        let mut choices: Vec<_> = h.get_all_by_label("Loop Duplex").collect();
        assert_eq!(choices.len(), 2);
        choices.sort_by(|first, second| first.rect().min.y.total_cmp(&second.rect().min.y));
        choices[0].click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert_eq!(session.track(id).unwrap().mixer.input, soundcraft_model::Route::Hardware("Loop Duplex".into()));
        assert!(session.bus_by_name("Loop Duplex").is_some());
    }

    #[test]
    fn disabling_one_input_assignment_preserves_the_shared_bus_and_reopens_inactive() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};

        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let source = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Source"));
        let returns = ["Return A", "Return B"].map(|name| session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some(name)));
        let bus = session.add_bus("Shared program", ChannelFormat::Stereo);
        let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.15; 512], vec![0.25; 512]] };
        let media = soundcraft_engine::io::add_source(&mut session, "Generated stereo", audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Program", media, 0, 0, 512);
        soundcraft_engine::edit::place_clip(&mut session, source, clip);
        session.track_mut(source).unwrap().mixer.output = Route::Bus(bus);
        for id in returns {
            session.track_mut(id).unwrap().mixer.input = Route::Bus(bus);
        }
        let app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(egui::vec2(1400.0, 1000.0))
            .build_ui_state(|ui, app| super::super::content(app, ui), app);
        let mut mix = soundcraft_mix::MixEngine::new(48_000.0, 256);
        let mut pcm = vec![vec![0.0; 256]; 2];
        let mut peaks = |app: &SoundApp| {
            mix.render(app.engine.session(), 0, 256, &mut pcm);
            returns.map(|id| mix.meters[&id].peak[0])
        };
        let both = peaks(h.state());
        assert!(both[0] > 0.1 && both[1] > 0.1);
        h.run_steps(3);
        let selector = "Input for Return A";
        h.get_by_role_and_label(Role::ComboBox, selector).click();
        h.run_steps(2);
        h.get_by_label("Deactivate Input Assignment").click();
        h.run_steps(2);
        assert_eq!(peaks(h.state()), [0.0, both[1]]);
        assert_eq!(h.get_by_role_and_label(Role::ComboBox, selector).value().as_deref(), Some("Shared program (inactive)"));
        let (bytes, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
        soundcraft_engine::io::open_session_bytes(&mut h.state_mut().engine, "Inputs.scraftz", &bytes).unwrap();
        assert_eq!(peaks(h.state()), [0.0, both[1]]);
        assert!(returns.iter().all(|id| h.state().engine.session().track(*id).unwrap().mixer.input == Route::Bus(bus)));

        h.run_steps(2);
        h.get_by_role_and_label(Role::ComboBox, selector).click();
        h.run_steps(2);
        h.get_by_label("Activate Input Assignment").click();
        h.run_steps(2);
        assert_eq!(peaks(h.state()), both);
    }

    #[test]
    fn bus_selector_reveals_input_output_and_send_users_then_restores_visibility() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Route, SendSlot, Session, TrackKind};
        let mut s = Session::default();
        let input = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Return"));
        let output = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Output"));
        let send = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Send"));
        let unrelated = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Other"));
        let bus = s.add_bus("Shared", ChannelFormat::Stereo);
        s.track_mut(input).unwrap().mixer.input = Route::Bus(bus);
        s.track_mut(input).unwrap().hidden = true;
        s.track_mut(output).unwrap().mixer.output = Route::Bus(bus);
        s.track_mut(send).unwrap().mixer.sends[3] = Some(SendSlot::new(Route::Bus(bus)));
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
        let users = app.run("mix.bus_users", json!({"bus": "Shared"})).unwrap()["tracks"].as_array().unwrap().clone();
        assert_eq!(users.len(), 3);
        assert_eq!(users[0], json!({"track": input.0, "name": "Return", "input": true, "output": false, "sends": []}));
        assert_eq!(users[1], json!({"track": output.0, "name": "Output", "input": false, "output": true, "sends": []}));
        assert_eq!(users[2], json!({"track": send.0, "name": "Send", "input": false, "output": false, "sends": [3]}));
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(egui::vec2(1600.0, 1000.0))
            .build_ui_state(
                move |ui, app| {
                    let selector = ui.button("Select output");
                    super::route_popup(app, &selector, output, false);
                    super::super::content(app, ui);
                },
                app,
            );
        h.run_steps(3);
        let shown = |h: &Harness<'_, SoundApp>, track| h.query_by_role_and_label(Role::ComboBox, &format!("Automation mode for {track}")).is_some();
        assert!(!shown(&h, "Return") && shown(&h, "Other"));

        h.get_by_label("Select output").click();
        h.run_steps(2);
        h.get_by_label("Show tracks using Shared").click();
        h.run_steps(3);
        assert!(shown(&h, "Return") && shown(&h, "Output") && shown(&h, "Send"));
        assert!(!shown(&h, "Other"));
        assert!(h.state().engine.session().track(input).unwrap().hidden);
        assert!(!h.state().engine.session().track(unrelated).unwrap().hidden);

        h.get_by_label("Restore Track Visibility").click();
        h.run_steps(3);
        assert!(!shown(&h, "Return") && shown(&h, "Other"));
    }
}

#[cfg(test)]
mod midi_input_tests {
    use super::*;

    #[test]
    fn a_midi_track_names_its_device_and_channel_on_the_input_selector() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let midi = app.run("track.new", json!({"name": "Synth", "kind": "instrument"})).unwrap()["tracks"][0].as_u64().unwrap();
        let audio = app.run("track.new", json!({"name": "Vox", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap();
        let shown = |app: &SoundApp, id: u64| input_name(app, app.engine.session().track(TrackId(id)).unwrap());
        assert_eq!(shown(&app, midi), "All MIDI", "a new MIDI track listens to every device and channel");
        for (input, text) in [
            ("MIDI:10:Drum Pad", "Drum Pad ch 10"),
            ("MIDI:*:Keys", "Keys"),
            ("MIDI:2:*", "All ch 2"),
            ("MIDI:99:*", "All MIDI"),
            ("none", "All MIDI"),
        ] {
            app.run("track.input", json!({"tracks": [midi], "input": input})).unwrap();
            assert_eq!(shown(&app, midi), text, "{input}");
        }
        assert_eq!(shown(&app, audio), "In 1", "an audio track still shows its audio input");
    }
}

#[cfg(test)]
mod no_input_tests {
    use super::input_name;
    use crate::{Services, SoundApp};
    use serde_json::json;

    /// An audio or aux track set to no input says so (it showed "In 1", or "no output" on an aux).
    #[test]
    fn no_input_reads_no_input_on_the_selector() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"format": "mono"})).unwrap();
        app.run("track.new", json!({"kind": "aux"})).unwrap();
        app.run("track.input", json!({"tracks": [app.engine.session().tracks[0].id.0], "input": "none"})).unwrap();
        for track in &app.engine.session().tracks {
            assert_eq!(input_name(&app, track), "no input", "{}", track.name);
        }
    }
}

#[cfg(test)]
mod bus_master_tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    /// Organize by › Width is a real menu control, not just an engine query.
    #[test]
    fn output_menu_organizes_destinations_by_width_from_the_ui() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        session.add_bus("Wide Bus", ChannelFormat::Surround51);
        session.add_track(TrackKind::Master, ChannelFormat::Stereo, Some("Order Master"));
        let app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1_600.0, 1_000.0)).build_ui_state(
            |ui, app| {
                app.logic(ui.ctx());
                super::super::content(app, ui);
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Output for Order Master").click();
        h.run_steps(3);
        h.get_by_label("Width").click();
        h.run_steps(2);
        assert_eq!(h.state_mut().run("setup.io_route_menu", json!({})).unwrap()["order"], "width");
    }

    #[test]
    fn master_output_selector_controls_only_the_assigned_bus_and_its_return() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let target = session.add_bus("Dialogue Submix", ChannelFormat::Stereo);
        let other = session.add_bus("Separate Feed", ChannelFormat::Stereo);
        let master = session.add_track(TrackKind::Master, ChannelFormat::Stereo, Some("Bus Control"));
        let receiver = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Dialogue Return"));
        session.track_mut(receiver).unwrap().mixer.input = Route::Bus(target);
        for (name, route, pcm) in
            [("Dialogue", Route::Bus(target), [0.2, 0.15]), ("Direct", Route::Main, [0.05, 0.1]), ("Outside", Route::Bus(other), [0.03, 0.06])]
        {
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
            session.track_mut(track).unwrap().mixer.output = route;
            let source = soundcraft_engine::io::add_source(
                &mut session,
                name,
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: pcm.map(|sample| vec![sample; 1_024]).into() },
                None,
                FileFormat::Wav,
            );
            let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 1_024);
            soundcraft_engine::edit::place_clip(&mut session, track, clip);
        }
        let app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1_600.0, 1_000.0)).build_ui_state(
            |ui, app| {
                app.logic(ui.ctx());
                super::super::content(app, ui);
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Output for Bus Control").click();
        h.run_steps(3);
        h.get_by_label("Dialogue Submix").click();
        h.run_steps(3);
        assert_eq!(h.state().engine.session().track(master).unwrap().mixer.output, Route::Bus(target));
        h.state_mut().run("mix.volume", json!({"track":master,"db":-6.0206})).unwrap();
        let s = h.state().engine.session();
        let span = Range::new(0, 256);
        let [target_pcm, outside, main] = [
            soundcraft_mix::render_bus(s, target, span, 256),
            soundcraft_mix::render_bus(s, other, span, 256),
            soundcraft_mix::render_range(s, span, 256),
        ];
        for (actual, expected) in [(&target_pcm, [0.1, 0.075]), (&outside, [0.03, 0.06]), (&main, [0.15, 0.175])] {
            for (channel, target) in actual.iter().zip(expected) {
                assert!((channel[64] - target).abs() < 1e-5, "{} vs {target}", channel[64]);
            }
        }
    }

    #[test]
    fn duplicate_master_starts_inactive_and_can_control_a_different_bus_independently() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let alternate = session.add_bus("Independent Master Path", ChannelFormat::Stereo);
        let master = session.add_track(TrackKind::Master, ChannelFormat::Stereo, Some("Main Master"));
        let settings = &mut session.track_mut(master).unwrap().mixer;
        settings.volume_db = -6.0206;
        let mut insert = soundcraft_model::Insert::new("compressor");
        insert.params.insert("threshold".into(), -12.0);
        insert.bypass = true;
        settings.inserts[0] = Some(insert);
        for (name, route, pcm) in [("Direct tone", Route::Main, [0.3, 0.2]), ("Alternate tone", Route::Bus(alternate), [0.16, 0.12])] {
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
            session.track_mut(track).unwrap().mixer.output = route;
            let source = soundcraft_engine::io::add_source(
                &mut session,
                name,
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: pcm.map(|sample| vec![sample; 1024]).into() },
                None,
                FileFormat::Wav,
            );
            let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 1024);
            soundcraft_engine::edit::place_clip(&mut session, track, clip);
        }
        let render = |session: &Session| {
            let span = Range::new(0, 256);
            let main = soundcraft_mix::render_range(session, span, 128);
            let bus = soundcraft_mix::render_bus(session, alternate, span, 128);
            [[main[0][64], main[1][64]], [bus[0][64], bus[1][64]]]
        };
        let reference = render(&session);
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
        app.dialogs.open_duplicate_tracks(vec![master]);
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(egui::vec2(1600.0, 1000.0))
            .build_ui_state(
                |ui, app: &mut SoundApp| {
                    super::super::content(app, ui);
                    crate::dialogs::show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::Button, "Duplicate").click();
        h.run_steps(3);
        let session = h.state().engine.session();
        let duplicate = session.track_by_name("Main Master.dup").unwrap();
        let second = duplicate.id;
        assert_eq!(duplicate.mixer, session.track(master).unwrap().mixer);
        assert!(session.edit.flag(&soundcraft_model::inactive_output_flag(second)));
        assert_eq!(render(session), reference);
        assert!(h.state_mut().run("track.output_active", json!({"track": second, "active": true})).is_err());

        let selector = h.get_by_role_and_label(egui::Role::ComboBox, "Output for Main Master.dup");
        assert!(selector.value().is_some_and(|name| name.ends_with(" (inactive)")));
        selector.click();
        h.run_steps(3);
        h.get_by_label("Independent Master Path").click();
        h.run_steps(3);
        let session = h.state().engine.session();
        assert_eq!(session.track(second).unwrap().mixer.output, Route::Bus(alternate));
        assert!(!session.edit.flag(&soundcraft_model::inactive_output_flag(second)));
        let [main, bus] = render(session);
        assert_eq!(main, reference[0]);
        for (measured, unattenuated) in bus.into_iter().zip(reference[1]) {
            assert!((measured - unattenuated * 0.5).abs() < 1e-5);
        }
        assert!(h.state_mut().engine.undo());
        assert_eq!(render(h.state().engine.session()), reference);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod direct_output_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind, output_fanout};
    use soundcraft_time::Range;

    #[test]
    fn direct_output_chooser_fans_out_compensated_pcm_and_removes_only_the_clicked_path() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        session.edit.delay_compensation = true;
        let [first, second] = ["Direct A", "Direct B"].map(|name| session.add_bus(name, ChannelFormat::Stereo));
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Source"));
        let source = soundcraft_engine::io::add_source(
            &mut session,
            "Original direct-output impulse",
            craft_audio::AudioBuffer {
                sample_rate: 48_000,
                channels: [0.5, -0.25].map(|level| (0..2048).map(|index| if index == 523 { level } else { 0.0 }).collect()).into(),
            },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Impulse", source, 0, 0, 2048);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let mut engine = soundcraft_engine::Engine::new(session);
        engine.execute("edit.select", &json!({"tracks": [track]})).unwrap();
        engine.execute("track.output", &json!({"track": track, "output": "Direct A"})).unwrap();
        engine.execute("mix.volume", &json!({"track": track, "db": -6.0206})).unwrap();
        engine
            .execute("mix.insert", &json!({"track": track, "slot": 0, "plugin": "compressor", "params": {"threshold":0.0, "lookahead":4.0}}))
            .unwrap();
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    let button = ui.button("Track output");
                    route_popup(app, &button, track, false);
                },
                app,
            );
        h.run_steps(3);
        let buses = |app: &SoundApp| [first, second].map(|bus| soundcraft_mix::render_bus(app.engine.session(), bus, Range::new(0, 1024), 128));
        let [baseline, empty] = buses(h.state());
        assert_eq!(baseline[0].iter().position(|sample| sample.abs() > 0.05), Some(523));
        assert!((baseline[0][523] - 0.25).abs() < 1e-6);
        assert_eq!(empty, vec![vec![0.0; 1024]; 2]);

        let select = |h: &mut Harness<'_, SoundApp>, label: &str| {
            if h.query_by_role_and_label(egui::Role::CheckBox, label).is_none() {
                h.get_by_label("Track output").click();
                h.run_steps(3);
                h.get_by_label("Direct Output Assignments").hover();
                h.run_steps(6);
            }
            h.get_by_role_and_label(egui::Role::CheckBox, label).click();
            h.run_steps(3);
        };
        select(&mut h, "Direct B");
        assert_eq!(buses(h.state()), [baseline.clone(), baseline.clone()]);
        let session = h.state().engine.session();
        assert!(session.track(track).unwrap().mixer.sends.iter().all(Option::is_none));

        for command in ["track.output_active", "mix.mute"] {
            let inactive = command == "track.output_active";
            let params = |enable: bool| if inactive { json!({"track": track, "active": enable}) } else { json!({"track": track, "value": !enable}) };
            h.state_mut().run(command, params(false)).unwrap();
            assert_eq!(buses(h.state()), [empty.clone(), empty.clone()]);
            h.state_mut().run(command, params(true)).unwrap();
            assert_eq!(buses(h.state()), [baseline.clone(), baseline.clone()]);
        }
        select(&mut h, "Direct A");
        assert_eq!(buses(h.state()), [empty, baseline]);
        let session = h.state().engine.session();
        assert_eq!(output_fanout::routes(session, session.track(track).unwrap()).collect::<Vec<_>>(), [Route::Bus(second)]);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod rename_path_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn routing_selector_renames_the_shared_bus_without_changing_assignments_or_pcm() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let bus = session.add_bus("Shared old name", ChannelFormat::Stereo);
        let [first, second] = ["Source A", "Source B"].map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name)));
        let receiver = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Return"));
        session.track_mut(receiver).unwrap().mixer.input = Route::Bus(bus);
        for (track, levels) in [(first, [0.3, -0.2]), (second, [0.1, 0.15])] {
            let file = soundcraft_engine::io::add_source(
                &mut session,
                "Original shared path",
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: levels.map(|level| vec![level; 2048]).into() },
                None,
                FileFormat::Wav,
            );
            let clip = Clip::audio(session.new_clip_id(), "Shared program", file, 0, 0, 2048);
            soundcraft_engine::edit::place_clip(&mut session, track, clip);
            session.track_mut(track).unwrap().mixer.output = Route::Bus(bus);
        }
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.ui.mix_views = vec!["io".into()];
        let mut h = Harness::builder()
            .with_size(egui::vec2(1200.0, 850.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(
                |ui, app: &mut SoundApp| {
                    super::super::content(app, ui);
                    crate::dialogs::show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        let measure = |session: &Session| {
            let pcm = soundcraft_mix::render_range(session, Range::new(0, 128), 128);
            [pcm[0][40], pcm[1][40]]
        };
        let original = measure(h.state().engine.session());
        assert!((original[0] - 0.4).abs() < 1e-6);
        assert!((original[1] + 0.05).abs() < 1e-6);
        h.get_by_label("Output for Source A").click();
        h.run_steps(3);
        h.get_by_label("Rename bus…").click();
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::TextInput, "Name").focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("Renamed shared path".to_owned()));
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(4);

        for label in ["Output for Source A", "Output for Source B", "Input for Return"] {
            assert_eq!(h.get_by_label(label).value().as_deref(), Some("Renamed shared path"));
        }
        let session = h.state().engine.session();
        assert_eq!(session.bus(bus).unwrap().name, "Renamed shared path");
        for source in [first, second] {
            assert_eq!(session.track(source).unwrap().mixer.output, Route::Bus(bus));
        }
        assert_eq!(session.track(receiver).unwrap().mixer.input, Route::Bus(bus));
        assert_eq!(measure(session), original);
        assert!(h.state_mut().engine.undo());
        assert_eq!(h.state().engine.session().bus(bus).unwrap().name, "Shared old name");
        assert_eq!(measure(h.state().engine.session()), original);
    }

    #[test]
    fn generated_input_subpaths_route_mono_tracks_and_parent_captures_stereo() {
        use crate::Services;
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Session, TrackKind};

        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let left = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Left"));
        let right = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Right"));
        let pair = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Pair"));
        for track in [left, right, pair] {
            session.track_mut(track).unwrap().mixer.record_arm = true;
        }
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
        app.run("setup.io_inputs", json!({"action":"create","name":"In 1-2","format":"stereo","first_channel":4})).unwrap();
        assert_eq!(app.run("setup.io_inputs", json!({"action":"list"})).unwrap()["paths"].as_array().unwrap().len(), 3);
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(egui::vec2(1600.0, 1000.0))
            .build_ui_state(|ui, app| super::super::content(app, ui), app);
        h.run_steps(4);
        for (track, label) in [(left, "In 1-2 L"), (right, "In 1-2 R"), (pair, "In 1-2")] {
            let name = h.state().engine.session().track(track).unwrap().name.clone();
            h.get_by_role_and_label(Role::ComboBox, &format!("Input for {name}")).click();
            h.run_steps(2);
            h.event(egui::Event::Text(label.to_string()));
            h.run_steps(2);
            h.get_by_label(label).click();
            h.run_steps(2);
        }
        let session = h.state().engine.session();
        assert_eq!(session.track(left).unwrap().mixer.input, soundcraft_model::Route::Hardware("In 1-2 L".into()));
        assert_eq!(session.track(right).unwrap().mixer.input, soundcraft_model::Route::Hardware("In 1-2 R".into()));
        assert_eq!(session.track(pair).unwrap().mixer.input, soundcraft_model::Route::Hardware("In 1-2".into()));

        let dir = std::env::temp_dir().join(format!("soundcraft-input-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let plan = soundcraft_engine::io::plan_takes(&h.state().engine, &dir, 6).unwrap();
        let inputs = |track| plan.iter().find(|(id, _, _)| *id == track).unwrap().1.clone();
        assert_eq!(inputs(left), [4], "the named path starts at the explicit device channel");
        assert_eq!(inputs(right), [5]);
        assert_eq!(inputs(pair), [4, 5], "the parent records the matching stereo pair");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
