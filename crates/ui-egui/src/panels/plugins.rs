use super::{Color32, Sense, SoundApp, Stroke, Tokens, Ui, json, mono, pos2, vec2};
use std::io::Write as _;

mod drum_pads;

mod editor_target;
mod plugin_aux;
pub(crate) use plugin_aux::menu as plugin_aux_menu;
pub(crate) mod hosted_sample;
mod multi_mono;
#[cfg(test)]
mod preset_compare_test;
mod spatial_automation;

pub(crate) fn plugin_window_id(track: soundcraft_model::TrackId, slot: usize) -> egui::Id {
    egui::Id::unique(("plugin", track.0, slot))
}

/// Draw plugin windows for instrument and insert slots that still exist, removing closed ones from the list.
pub(super) fn plugin_windows(app: &mut SoundApp, ctx: &egui::Context) {
    let wins = app.ui.plugin_windows.clone();
    app.plugin_window_ids.retain(|target, _| wins.contains(target));
    let mut keep = Vec::new();
    for (tid, slot) in wins {
        // The instrument slot (an instrument track's instrument) or an insert slot.
        let instrument = slot == soundcraft_mix::INSTRUMENT_SLOT;
        let Some((tname, ins)) = app.engine.session().track(tid).and_then(|t| {
            let ins = if instrument { t.instrument.clone() } else { t.mixer.inserts.get(slot).cloned().flatten() };
            ins.map(|i| (t.name.clone(), i))
        }) else {
            continue;
        };
        let Some(info) = crate::mix_window::plugin_info(&ins.plugin) else { continue };
        let surface_parameters: Vec<_> = if !instrument && app.midi_surface_source().is_some() {
            soundcraft_engine::cmd::MIDI_SURFACE_PARAMETER_CC
                .filter_map(|cc| soundcraft_engine::cmd::midi_surface_parameter(app.engine.session(), cc))
                .filter(|binding| binding.track == tid && binding.slot == slot)
                .map(|binding| binding.parameter.id)
                .collect()
        } else {
            Vec::new()
        };
        let place = if instrument { "instrument".to_string() } else { char::from(b'a'.saturating_add(slot as u8)).to_string() };
        let id = editor_target::window_id(app, (tid, slot));
        let mut open = true;
        let mut target = None;
        let shown = egui::Window::new(format!("{tname} · {place} · {}", info.name))
            .id(id)
            .open(&mut open)
            .default_width(340.0)
            .default_pos(egui::pos2(ctx.content_rect().width() - 380.0, 120.0))
            .show(ctx, |ui| {
                target = editor_target::select(app, ui, (tid, slot), &tname, &place);
                ui.horizontal(|ui| {
                    // Bypass and presets act on insert slots.
                    if !instrument {
                        ui.label(egui::RichText::new(&ins.preset).color(Tokens::current().text_dim));
                        let label = crate::localization::text(if ins.bypass { "BYPASSED" } else { "Bypass" });
                        if ui.button(label).clicked() {
                            let _ = app.run("mix.insert_bypass", json!({"track": tid.0, "slot": slot}));
                        }
                        ui.menu_button(crate::localization::text("Presets v"), |ui| preset_menu(app, ui, tid, slot, info, &ins));
                        let selected = app.preset_is_auditioning(tid, slot);
                        if ui
                            .add_enabled(
                                app.can_compare_preset(tid, slot) && app.current_preset_cycle((tid, slot)).is_none(),
                                egui::Button::selectable(selected, crate::localization::text("Compare Preset")),
                            )
                            .clicked()
                        {
                            app.toggle_preset_audition(tid, slot);
                        }
                    }
                    plugin_aux_menu(app, ui, tid, (!instrument).then_some(slot), &ins.plugin);
                    if soundcraft_mix::is_third_party(&ins.plugin) {
                        let open = app.player.as_ref().is_some_and(|p| p.editor_open(tid, slot));
                        let available = app.player.as_ref().is_some_and(|p| p.has_editor(tid, slot));
                        let label = crate::localization::text(if open { "Close Plugin Editor" } else { "Open Plugin Editor" });
                        let resp = ui.add_enabled(available, egui::Button::new(label));
                        let resp = if available {
                            resp
                        } else {
                            resp.on_disabled_hover_text(crate::localization::text("This plugin has no editor of its own, or it is not loaded"))
                        };
                        if resp.clicked()
                            && let Some(p) = &app.player
                        {
                            if open {
                                p.close_editor(tid, slot);
                            } else if let Err(e) = p.open_editor(tid, slot) {
                                app.ui.status = format!("{}: {}", info.name, crate::localization::error_text(&e.to_string()));
                            }
                        }
                    }
                });
                if !instrument {
                    preset_cycle_controls(app, ui, (tid, slot));
                }
                if !instrument && info.params.iter().any(|param| soundcraft_dsp::insert_automation_eligible(&ins.plugin, param)) {
                    surface_layouts::menu(app, ui, tid, slot);
                    let flag = soundcraft_model::plugin_automation_protected_flag(tid, slot);
                    let mut protected = app.engine.session().edit.flag(&flag);
                    if ui
                        .checkbox(&mut protected, crate::localization::text("Protect Automation"))
                        .on_hover_text(crate::localization::text("Keep existing plugin automation playing while preventing new recordings."))
                        .changed()
                    {
                        let _ = app.run("automation.plugin_protect", json!({"track": tid.0, "slot": slot, "value": protected}));
                    }
                }
                if !instrument {
                    multi_mono::menu(app, ui, tid, slot, &ins, info);
                    spatial_automation::menu(app, ui, tid, slot, info);
                    compressor_key_input(app, ui, tid, slot, &ins.plugin);
                    if ins.plugin == soundcraft_dsp::plugins::convolution::ID {
                        impulse_response(app, ui, tid, slot, &ins);
                    }
                }
                if instrument && soundcraft_mix::is_third_party(&ins.plugin) {
                    hosted_sample::show(app, ui, tid, &ins.plugin);
                    // A hosted instrument keeps its sounds and settings in its own editor.
                    ui.label(
                        egui::RichText::new(crate::localization::text("Load and edit sounds in the plugin's own editor."))
                            .color(Tokens::current().text_dim),
                    );
                    return;
                }
                let synth = instrument && ins.plugin == super::synth_modulation::INSTRUMENT;
                if synth {
                    super::synth_modulation::draw(app, ui, tid, &ins);
                    super::synth_modulation::draw_arpeggiator(app, ui, tid, &ins);
                }
                if instrument && ins.plugin == crate::sampler_window::SAMPLER {
                    crate::sampler_window::sample_strip(app, ui, tid, &ins);
                }
                if instrument && ins.plugin == soundcraft_model::drum_samples::DRUM_SYNTH_ID {
                    drum_pads::show(app, ui, tid, &ins);
                    super::drum_samples::draw(app, ui, tid, &ins);
                    super::drum_pattern::draw(app, ui, tid, &ins);
                    ui.add_space(4.0);
                }
                let mod_delay = info.id == "mod_delay";
                let synced_delay = mod_delay && ins.params.get("tempo_sync").copied().unwrap_or(0.0) >= 0.5;
                if synced_delay {
                    let session = app.engine.session();
                    let ticks = session.tempo.samples_to_ticks(app.position(), session.sample_rate);
                    let bpm = session.tempo.tempo_at_tick(ticks);
                    let channels = session.track(tid).map_or(2, |track| track.channels());
                    let division = ins.params.get("division").copied().unwrap_or(3.0) as usize;
                    let requested = soundcraft_dsp::plugins::modulation::tempo_delay_ms(bpm, division);
                    let limit = soundcraft_dsp::plugins::modulation::tempo_delay_limit_ms(session.sample_rate.hz() as f32, channels);
                    if requested > limit {
                        let duration = format!("{:.2}", limit / 1000.0);
                        ui.label(crate::localized_format!("Delay limited to {duration} s", duration = duration));
                    }
                }
                if info.id == "eq_7band" || info.id == "eq_1band" {
                    eq_curve(ui, info.id, &ins);
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    // Built-in parameters are translated; a third-party plugin supplies its own names.
                    let localize_params = !soundcraft_mix::is_third_party(&ins.plugin);
                    let show_automation = !instrument && localize_params;
                    let columns = if show_automation { 5 } else { 3 };
                    egui::Grid::new(("pg", tid.0, slot)).num_columns(columns).show(ui, |ui| {
                        for p in info.params.iter().filter(|param| !drum_pads::uses_pad_controls(&ins.plugin, param.id)) {
                            if synth && super::synth_modulation::owns(p.id) {
                                continue;
                            }
                            if mod_delay && ((synced_delay && p.id == "time") || (!synced_delay && p.id == "division")) {
                                continue;
                            }
                            let v = ins.params.get(p.id).copied().unwrap_or(p.default);
                            let label_text = if localize_params { crate::localization::text(p.name) } else { p.name };
                            let label = if instrument && localize_params {
                                ui.add(egui::Label::new(label_text).sense(Sense::click()))
                            } else {
                                ui.label(label_text)
                            };
                            let mut x = v;
                            let resp = if !p.choices.is_empty() {
                                let mut idx = x.round().max(0.0) as usize;
                                let selected = p.choices.get(idx).copied().unwrap_or("?");
                                let selected_text = if localize_params { crate::localization::text(selected) } else { selected };
                                let r = egui::ComboBox::from_id_salt(("pc", tid.0, slot, p.id)).selected_text(selected_text).show_ui(ui, |ui| {
                                    for (i, c) in p.choices.iter().enumerate() {
                                        let choice_text = if localize_params { crate::localization::text(c) } else { c };
                                        ui.selectable_value(&mut idx, i, choice_text);
                                    }
                                });
                                x = idx as f32;
                                // An Alt-click (Option-click on a Mac) returns the choice to its
                                // default, as on the sliders, instead of opening the list.
                                if r.response.clicked() && ui.input(|i| i.modifiers.alt) {
                                    x = p.default;
                                    egui::Popup::close_all(ui.ctx());
                                }
                                r.response
                            } else {
                                let mut wide = f64::from(x);
                                let mut sl = crate::widgets::FineSlider::new(&mut wide, f64::from(p.min)..=f64::from(p.max))
                                    .id_salt(p.id)
                                    .show_value(false)
                                    .default_value(f64::from(p.default));
                                if instrument && crate::sampler_window::whole_number(&ins.plugin, p.id) {
                                    sl = sl.integer();
                                }
                                if p.taper == soundcraft_dsp::Taper::Log && p.min > 0.0 {
                                    sl = sl.logarithmic(true);
                                }
                                let r = sl.show(ui);
                                x = wide as f32;
                                r
                            };
                            // The grid cell's painted label is not an accesskit name; tie the
                            // combo box or slider to it so screen readers and label queries find it.
                            let resp = resp.labelled_by(label.id);
                            let learning = instrument && app.instrument_midi_learning == Some((tid, info.id, p.id));
                            if instrument && localize_params {
                                instrument_midi_learn_menu(app, &label, tid, info.id, p.id, learning);
                            }
                            if (x - v).abs() > f32::EPSILON && instrument {
                                let _ = app.engine.execute_merged(
                                    "mix.instrument_param",
                                    &json!({"track": tid.0, "param": p.id, "value": x}),
                                    &format!("instrument_param:{}:{}", tid.0, p.id),
                                );
                            } else if (x - v).abs() > f32::EPSILON {
                                app.move_insert_parameter(tid, slot, p.id, x, resp.is_pointer_button_down_on());
                                if let Some(pl) = &app.player {
                                    // Keep the plugin's own editor in step.
                                    pl.editor_set_param(tid, slot, p.id, x);
                                }
                            }
                            let shown = if instrument {
                                crate::sampler_window::format_param(&ins.plugin, p, x)
                            } else {
                                app.player.as_ref().and_then(|pl| pl.editor_value_text(tid, slot, p.id, x)).unwrap_or_else(|| p.format(x))
                            };
                            let shown = if learning { crate::localization::text("Move a MIDI control").to_owned() } else { shown };
                            ui.label(egui::RichText::new(shown).font(mono(11.0)));
                            if show_automation {
                                let eligible = soundcraft_dsp::insert_automation_eligible(&ins.plugin, p);
                                let status = parameter_automation_status(app.engine.session(), tid, &ins, slot, p.id, eligible);
                                let status = crate::localization::text(status);
                                if surface_parameters.contains(&p.id) {
                                    let surface = crate::localization::text("Controlled by MIDI surface");
                                    ui.vertical(|ui| {
                                        ui.label(status);
                                        ui.label(surface);
                                    });
                                    resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(format!("{status}\n{surface}")));
                                } else {
                                    ui.label(status);
                                    resp.ctx.accesskit_node_builder(resp.id, |node| node.set_description(status));
                                }
                                if eligible {
                                    let flag = soundcraft_model::plugin_automation_arm_flag(tid, slot, p.id);
                                    let mut armed = app.engine.session().edit.flag(&flag);
                                    if ui.checkbox(&mut armed, crate::localized_format!("Arm {}", label_text)).changed() {
                                        let _ =
                                            app.run("automation.plugin_arm", json!({"track": tid.0, "slot": slot, "param": p.id, "value": armed}));
                                    }
                                } else {
                                    ui.label("");
                                }
                            }
                            ui.end_row();
                        }
                    });
                });
            });
        if let Some(w) = shown
            && instrument
            && ins.plugin == crate::sampler_window::SAMPLER
        {
            crate::sampler_window::drop_target(app, ctx, w.response.rect, tid);
        }
        if open {
            if let Some(target) = target {
                editor_target::retarget(app, (tid, slot), target, id);
                keep.push(target);
            } else {
                keep.push((tid, slot));
            }
        }
    }
    app.plugin_window_ids.retain(|target, _| keep.contains(target));
    app.ui.plugin_windows = keep;
    app.stop_closed_preset_auditions();
}

mod surface_layouts;

fn instrument_midi_learn_menu(
    app: &mut SoundApp,
    response: &egui::Response,
    track: soundcraft_model::TrackId,
    plugin: &'static str,
    param: &'static str,
    learning: bool,
) {
    let text = crate::localization::text;
    response.context_menu(|ui| {
        if learning {
            if ui.button(text("Cancel MIDI Learn")).clicked() {
                app.instrument_midi_learning = None;
                ui.close();
            }
        } else if ui.button(text("MIDI Learn")).clicked() {
            app.begin_instrument_midi_learn(track, plugin, param);
            ui.close();
        }
        let binding_label = soundcraft_engine::cmd::instrument_midi_bindings(app.engine.session())
            .find(|binding| binding.track == track && binding.parameter.id == param)
            .map(|binding| format!("{} · {} {} · CC {}", binding.port, text("Channel"), binding.channel, binding.cc));
        if let Some(label) = binding_label {
            ui.label(label);
            if ui.button(text("Clear MIDI Learn")).clicked() {
                if app.instrument_midi_learning == Some((track, plugin, param)) {
                    app.instrument_midi_learning = None;
                }
                let _ = app.run("mix.instrument_midi_learn", json!({"track": track.0, "param": param, "source": null}));
                ui.close();
            }
        }
    });
}

fn impulse_response(app: &mut SoundApp, ui: &mut Ui, track: soundcraft_model::TrackId, slot: usize, insert: &soundcraft_model::Insert) {
    let session = app.engine.session();
    let response = match insert.sample {
        Some(id) if session.pool.get(id).is_some() => {
            let name = session.source(id).map_or("", |source| source.name.as_str());
            crate::localized_format!("Loaded impulse response {name}", name = name)
        }
        Some(_) => crate::localization::text("Impulse response is missing").to_owned(),
        None => crate::localization::text("No impulse response loaded").to_owned(),
    };
    let status = ui.label(&response);
    status.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &response));
    ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
    ui.horizontal(|ui| {
        let load = ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(crate::localization::text("Load Impulse Response…")));
        if load.clicked()
            && let Some(pick) = &app.services.pick_open
            && let Some(path) = pick("mix.convolution_load", craft_audio::DECODE_EXTENSIONS)
        {
            match crate::dialogs::unicode(&path) {
                Ok(path) => {
                    let _ = app.run("mix.convolution_load", json!({"track": track.0, "slot": slot, "path": path}));
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
        if ui.add_enabled(insert.sample.is_some(), egui::Button::new(crate::localization::text("Clear Impulse Response"))).clicked() {
            let _ = app.run("mix.convolution_clear", json!({"track": track.0, "slot": slot}));
        }
    });
}

fn parameter_automation_status(
    session: &soundcraft_model::Session,
    track: soundcraft_model::TrackId,
    insert: &soundcraft_model::Insert,
    slot: usize,
    param: &str,
    eligible: bool,
) -> &'static str {
    use soundcraft_model::{AUTOMATION_SUSPENDED, AutoParam, plugin_automation_write_enabled};
    let Some(track) = session.track(track) else { return "Automation off" };
    if eligible && plugin_automation_write_enabled(&session.edit, track, insert, slot, param) {
        return "Automation write enabled";
    }
    let reads = !session.edit.flag(AUTOMATION_SUSPENDED)
        && !track.inactive
        && insert.active
        && !insert.bypass
        && track.mixer.automation_mode.reads()
        && insert.params.contains_key(param)
        && track.lane(&AutoParam::Plugin { slot: slot as u8, param: param.into() }).is_some_and(|lane| {
            !lane.points.is_empty()
                && soundcraft_model::automation_lane_enabled(&session.edit, soundcraft_model::AutomationLaneAccess::Read, track.id, &lane.param)
        });
    if reads { "Automation read" } else { "Automation off" }
}

fn eq_curve(ui: &mut Ui, id: &str, ins: &soundcraft_model::Insert) {
    let t = Tokens::current();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(300.0), 110.0), Sense::hover());
    ui.painter().rect_filled(r, 4.0, Color32::from_rgb(14, 18, 22));
    let n = 160;
    let freqs: Vec<f32> = (0..n).map(|i| 20.0 * 1000f32.powf(i as f32 / (n - 1) as f32)).collect();
    let params: Vec<(&str, f32)> = ins.params.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let resp = if id == "eq_7band" {
        soundcraft_dsp::eq7_response(&params, &freqs, 48_000.0)
    } else {
        soundcraft_dsp::eq1_response(&params, &freqs, 48_000.0)
    };
    for db in [-12.0f32, 0.0, 12.0] {
        let y = r.center().y - db / 18.0 * r.height() * 0.5;
        ui.painter().line_segment([pos2(r.min.x, y), pos2(r.max.x, y)], Stroke::new(1.0, Color32::from_rgb(40, 50, 60)));
    }
    let pts: Vec<egui::Pos2> = resp
        .iter()
        .enumerate()
        .map(|(i, db)| pos2(r.min.x + r.width() * i as f32 / (n - 1) as f32, r.center().y - db.clamp(-18.0, 18.0) / 18.0 * r.height() * 0.5))
        .collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0, t.counter_text)));
}

/// Folder for a plugin's user presets.
fn preset_dir(app: &SoundApp, plugin: &str) -> Option<std::path::PathBuf> {
    app.preset_dir.as_ref().map(|d| d.join(crate::preset_folder_name(plugin)))
}

/// Write a preset without following a link, so a Nightly profile cannot write outside itself: the
/// plugin's folder must be a real directory and the preset file a real file (or absent). The body is
/// staged in the same folder and renamed over the name, which replaces a link there instead of
/// writing through it.
pub(crate) fn save_preset(dir: &std::path::Path, name: &str, body: &serde_json::Value) -> std::io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => {}
        Ok(_) => return Err(std::io::Error::other("the preset folder is not a directory")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir_all(dir)?,
        Err(error) => return Err(error),
    }
    let target = dir.join(format!("{name}.json"));
    if std::fs::symlink_metadata(&target).is_ok_and(|meta| !meta.file_type().is_file()) {
        return Err(std::io::Error::other("the preset is not a regular file"));
    }
    let staged = dir.join(format!(".{name}.json.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&staged)?;
    if let Err(error) = file.write_all(body.to_string().as_bytes()) {
        drop(file);
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }
    drop(file);
    std::fs::rename(&staged, &target)
}

fn read_preset(dir: &std::path::Path, name: &str, info: &soundcraft_dsp::PluginInfo) -> Option<crate::InsertDefaultPreset> {
    let text = std::fs::read_to_string(dir.join(format!("{name}.json"))).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    if value.get("plugin").is_some_and(|plugin| plugin.as_str() != Some(info.id)) {
        return None;
    }
    let params = value
        .get("params")?
        .as_object()?
        .iter()
        .filter_map(|(key, raw)| {
            // Ignore removed parameter IDs so old user presets remain readable.
            let parameter = info.param(key)?;
            let number = raw.as_f64().filter(|number| number.is_finite())? as f32;
            Some((key.clone(), number.clamp(parameter.min, parameter.max)))
        })
        .collect();
    Some(crate::InsertDefaultPreset { name: name.to_owned(), params })
}

pub(crate) fn preset_file_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? == "json" { path.file_stem()?.to_str().map(str::to_owned) } else { None }
        })
        .collect();
    names.sort();
    names
}

fn session_preset_items(app: &mut SoundApp, ui: &mut Ui, track: soundcraft_model::TrackId, slot: usize, names: &[String]) {
    for name in names {
        if ui.button(name).clicked() {
            let _ = app.run("mix.session_preset_load", json!({"track": track, "slot": slot, "name": name}));
            ui.close();
        }
    }
}

fn user_preset_items(
    app: &mut SoundApp,
    ui: &mut Ui,
    track: soundcraft_model::TrackId,
    slot: usize,
    info: &soundcraft_dsp::PluginInfo,
    dir: &std::path::Path,
    names: &[String],
) {
    for name in names {
        if ui.button(name).clicked() {
            if let Some(preset) = read_preset(dir, name, info) {
                let _ = app.run("mix.insert_params", json!({"track": track, "slot": slot, "params": preset.params, "preset": preset.name}));
            } else {
                app.ui.status = crate::localization::text("Could not read the preset").into();
            }
            ui.close();
        }
    }
}

/// Named presets for the processor already in the insert selector's slot.
pub(crate) fn recall_insert_preset_menu(
    app: &mut SoundApp,
    ui: &mut Ui,
    track: soundcraft_model::TrackId,
    slot: usize,
    info: &soundcraft_dsp::PluginInfo,
) {
    let session_names = app.engine.session_insert_preset_names(info.id);
    let dir = preset_dir(app, info.id);
    let user_names = dir.as_deref().map_or_else(Vec::new, preset_file_names);
    if session_names.is_empty() && user_names.is_empty() {
        return;
    }
    ui.menu_button(crate::localization::text("Recall Plugin Preset"), |ui| {
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            if !session_names.is_empty() {
                ui.strong(crate::localization::text("Session Presets"));
                session_preset_items(app, ui, track, slot, &session_names);
            }
            if let Some(dir) = dir.as_deref().filter(|_| !user_names.is_empty()) {
                ui.strong(crate::localization::text("User Presets"));
                user_preset_items(app, ui, track, slot, info, dir, &user_names);
            }
        });
    });
}

pub(crate) fn preset_cycle_command(app: &mut SoundApp, id: &str, p: &serde_json::Value) -> Result<serde_json::Value, String> {
    use soundcraft_engine::cmd;
    let tracks = cmd::tracks_required(&app.engine, id, p).map_err(|error| error.to_string())?;
    let (&track, slot) =
        tracks.first().zip(cmd::insert_slot(&p["slot"])).ok_or_else(|| crate::localization::text("Select a plug-in insert").to_owned())?;
    let target = (track, slot);
    if id != "ui.preset_cycle_start" {
        return app.finish_preset_cycle(target, id == "ui.preset_cycle_use");
    }
    let insert = app.engine.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref());
    let (insert, info) = insert
        .and_then(|insert| crate::mix_window::plugin_info(&insert.plugin).map(|info| (insert, info)))
        .ok_or_else(|| crate::localization::text("Select a plug-in insert").to_owned())?;
    let candidate = |name, params: std::collections::BTreeMap<String, f32>| {
        let mut preset = insert.clone();
        preset.preset = name;
        preset.params.retain(|id, _| info.param(id).is_some());
        for (id, value) in params {
            if let Some(param) = info.param(&id) {
                preset.params.insert(id, param.clamp(value));
            }
        }
        preset
    };
    let mut presets: Vec<_> = app.engine.session_insert_presets(info.id).into_iter().map(|(name, params)| candidate(name, params)).collect();
    if let Some(dir) = preset_dir(app, info.id) {
        presets.extend(
            preset_file_names(&dir).into_iter().filter_map(|name| read_preset(&dir, &name, info)).map(|preset| candidate(preset.name, preset.params)),
        );
    }
    if presets.len() < 2 {
        return Err(crate::localization::text("Save two compatible presets to audition them in sequence").into());
    }
    let count = presets.len();
    if !app.ui.plugin_windows.contains(&target) {
        app.ui.plugin_windows.push(target);
    }
    app.start_preset_cycle(target, presets);
    Ok(json!({"presets": count}))
}

fn preset_cycle_action(app: &mut SoundApp, command: &str, (track, slot): (soundcraft_model::TrackId, usize)) {
    if let Err(error) = app.run(command, json!({"track": track, "slot": slot})) {
        app.ui.status = crate::localization::error_text(&error.to_string());
    }
}

fn preset_cycle_controls(app: &mut SoundApp, ui: &mut Ui, target: (soundcraft_model::TrackId, usize)) {
    let Some(name) = app.current_preset_cycle(target).map(str::to_owned) else { return };
    ui.horizontal(|ui| {
        let label = crate::localized_format!("Auditioning {}", name);
        let announced = ui.label(&label);
        ui.ctx().accesskit_node_builder(announced.id, |node| node.set_live(egui::accesskit::Live::Polite));
        if ui.button(crate::localization::text("Use Auditioned Preset")).clicked() {
            preset_cycle_action(app, "ui.preset_cycle_use", target);
        }
        if ui.button(crate::localization::text("Cancel Preset Audition")).clicked() {
            preset_cycle_action(app, "ui.preset_cycle_cancel", target);
        }
    });
}

/// Presets in the session and in the desktop user's preset library.
fn compressor_key_input(app: &mut SoundApp, ui: &mut Ui, track: soundcraft_model::TrackId, slot: usize, plugin: &str) {
    use soundcraft_model::sidechain;
    let session = app.engine.session();
    if !session.track(track).is_some_and(|track| sidechain::supports_insert_key(track.kind, plugin)) {
        return;
    }
    let assigned = sidechain::insert_key(&session.edit, track, slot);
    let mut key = assigned;
    let internal = crate::localization::text("Internal Detector");
    let buses: Vec<_> =
        session.busses.iter().filter(|bus| sidechain::supports_key_format(bus.format)).map(|bus| (bus.id, bus.name.as_str())).collect();
    let label = assigned
        .map_or(internal, |id| buses.iter().find(|(bus, _)| id == *bus).map_or(crate::localization::text("Unavailable Key Bus"), |(_, name)| *name));
    let caption = crate::localization::text("Key Input");
    egui::ComboBox::new(("compressor_key", track.0, slot), caption)
        .selected_text(label)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut key, None, internal);
            for (bus, name) in buses {
                ui.selectable_value(&mut key, Some(bus), name);
            }
        })
        .response
        .accessible_name(caption);
    if key != assigned
        && let Err(error) = app.run("mix.insert_key", json!({"track": track, "slot": slot, "bus": key}))
    {
        app.ui.status = crate::localization::error_text(&error.to_string());
    }
}

fn preset_menu(
    app: &mut SoundApp,
    ui: &mut Ui,
    tid: soundcraft_model::TrackId,
    slot: usize,
    info: &soundcraft_dsp::PluginInfo,
    ins: &soundcraft_model::Insert,
) {
    if ui.button(crate::localization::text("Copy Plug-in Settings")).clicked() {
        if let Err(error) = app.run("mix.insert_settings_copy", json!({"track": tid, "slot": slot})) {
            app.ui.status = error;
        }
        ui.close();
    }
    let compatible = app.engine.clipboard.plugin_settings.as_ref().is_some_and(|settings| settings.plugin == ins.plugin);
    if ui.add_enabled(compatible, egui::Button::new(crate::localization::text("Paste Plug-in Settings"))).clicked() {
        if let Err(error) = app.run("mix.insert_settings_paste", json!({"track": tid, "slot": slot})) {
            app.ui.status = error;
        }
        ui.close();
    }
    ui.separator();
    if ui.button(crate::localization::text("<factory default>")).clicked() {
        let defaults: serde_json::Map<String, serde_json::Value> = info.params.iter().map(|p| (p.id.to_string(), json!(p.default))).collect();
        let _ = app.run("mix.insert_params", json!({"track": tid.0, "slot": slot, "params": defaults, "preset": "<factory default>"}));
        ui.close();
    }
    let session_presets = app.engine.session_insert_preset_names(info.id);
    if !session_presets.is_empty() {
        ui.menu_button(crate::localization::text("Session Presets"), |ui| session_preset_items(app, ui, tid, slot, &session_presets));
    }
    let dir = preset_dir(app, info.id);
    let names = dir.as_deref().map_or_else(Vec::new, preset_file_names);
    if session_presets.len() + names.len() >= 2 && ui.button(crate::localization::text("Audition Presets")).clicked() {
        preset_cycle_action(app, "ui.preset_cycle_start", (tid, slot));
        ui.close();
    }
    let default = app.ui.insert_default_presets.get(info.id).map(|preset| preset.name.clone());
    if default.is_some() || !names.is_empty() {
        ui.menu_button(crate::localization::text("Default for New Inserts"), |ui| {
            if ui.selectable_label(default.is_none(), crate::localization::text("Use Factory Settings")).clicked() {
                app.recent_changed |= app.ui.insert_default_presets.remove(info.id).is_some();
                ui.close();
            }
            for name in &names {
                let label = crate::localized_format!("Set {} as Default", name);
                if ui.selectable_label(default.as_ref() == Some(name), label).clicked() {
                    if let Some(preset) = dir.as_ref().and_then(|dir| read_preset(dir, name, info)) {
                        app.ui.insert_default_presets.insert(info.id.to_owned(), preset);
                        app.recent_changed = true;
                    } else {
                        app.ui.status = crate::localization::text("Could not read the preset").into();
                    }
                    ui.close();
                }
            }
        });
    }
    if let Some(dir) = &dir {
        user_preset_items(app, ui, tid, slot, info, dir, &names);
    }
    ui.separator();
    let key = egui::Id::unique(("preset_name", app.doc_epoch, tid.0, slot));
    let mut name: String = ui.ctx().memory(|m| m.data.get_temp(key)).unwrap_or_else(|| format!("{} preset", info.name));
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(
            ui.add(egui::TextEdit::singleline(&mut name).desired_width(140.0)),
            crate::localization::text("Preset name"),
        );
        if let Some(dir) = &dir
            && ui.button(crate::localization::text("Save")).clicked()
        {
            let clean = soundcraft_engine::io::sanitize_name(&name);
            let body = json!({"format": "soundcraft-plugin-preset", "plugin": info.id, "params": ins.params});
            let ok = save_preset(dir, &clean, &body).is_ok();
            app.ui.status = if ok {
                crate::localized_format!("Saved preset {clean}", clean = clean)
            } else {
                crate::localization::text("Could not save the preset").into()
            };
            if ok {
                let _ = app.run("mix.insert_params", json!({"track": tid.0, "slot": slot, "params": {}, "preset": clean}));
            }
        }
        if ui.button(crate::localization::text("Save in Session")).clicked() {
            match app.run("mix.session_preset_save", json!({"track": tid, "slot": slot, "name": name})) {
                Ok(_) => {
                    app.ui.status = crate::localized_format!("Saved {} in the session", name.trim());
                    ui.close();
                }
                Err(error) => app.ui.status = error,
            }
        }
    });
    ui.ctx().memory_mut(|m| m.data.insert_temp(key, name));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_model::{ChannelFormat, TrackKind, sidechain};

    #[test]
    fn copied_plugin_settings_replay_on_another_instance_without_changing_its_curve_or_route() {
        use soundcraft_model::{AutoParam, Clip, Route, SourceAudio, SourceId};
        use soundcraft_time::Range;
        use std::sync::Arc;

        let _palette = crate::theme::lock_test_palette();
        let mut session = soundcraft_model::Session::default();
        let src = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source"));
        let dst = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Destination"));
        let bus = session.add_bus("Destination tap", ChannelFormat::Mono);
        let frames = 16_000;
        let audio_id = SourceId(37);
        let sample_rate = session.sample_rate.hz();
        let tone = (0..frames).map(|i| 0.2 * (std::f32::consts::TAU * 1000.0 * i as f32 / sample_rate as f32).sin()).collect();
        session.pool.insert(audio_id, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate, channels: vec![tone] })));
        let clip = Clip::audio(session.new_clip_id(), "Generated tone", audio_id, 0, 0, frames);
        let track = session.track_mut(dst).unwrap();
        track.playlist_mut().unwrap().clips.push(clip);
        track.mixer.output = Route::Bus(bus);

        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.run("mix.insert", json!({"track": src, "slot": 0, "plugin": "eq_1band", "preset": "Captured setting", "params": {"output_gain": -8.0}}))
            .unwrap();
        app.run("mix.insert", json!({"track": dst, "slot": 1, "plugin": "eq_1band", "params": {"output_gain": -20.0}})).unwrap();
        app.run("mix.insert_state", json!({"track": src, "slot": 0, "state": "AQID"})).unwrap();
        let parameter = AutoParam::Plugin { slot: 1, param: "q".into() };
        let lane = app.engine.session_mut().track_mut(dst).unwrap().lane_mut(&parameter);
        lane.set_point(0, 1.0);
        lane.set_point(4000, 4.0);
        let original_lane = lane.clone();
        let render = |app: &SoundApp| soundcraft_mix::render_bus(app.engine.session(), bus, Range::new(0, frames), 128);
        let dry = render(&app);
        app.ui.plugin_windows = vec![(src, 0)];
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(1500.0, 850.0))
            .build_ui_state(|ui, app: &mut SoundApp| plugin_windows(app, ui.ctx()), app);
        h.run_steps(4);
        h.get_by_label("Presets v").click();
        h.run_steps(2);
        h.get_by_label("Copy Plug-in Settings").click();
        h.run_steps(2);
        h.state_mut().run("mix.insert_param", json!({"track": src, "slot": 0, "param": "output_gain", "value": -14.0})).unwrap();

        h.state_mut().ui.plugin_windows = vec![(dst, 1)];
        h.run_steps(4);
        h.get_by_label("Presets v").click();
        h.run_steps(2);
        h.get_by_label("Paste Plug-in Settings").click();
        h.run_steps(4);
        let session = h.state().engine.session();
        let target = session.track(dst).unwrap();
        let settings = target.mixer.inserts[1].as_ref().unwrap();
        assert_eq!(settings.params["output_gain"], -8.0);
        assert_eq!(settings.preset, "Captured setting");
        assert_eq!(settings.state_bytes(), Some(vec![1, 2, 3]));
        assert_eq!(session.track(src).unwrap().mixer.inserts[0].as_ref().unwrap().params["output_gain"], -14.0);
        assert_eq!(target.mixer.output, Route::Bus(bus));
        assert_eq!(target.lane(&parameter), Some(&original_lane));
        let processed = render(h.state());
        let energy = |samples: &[f32]| samples.iter().skip(10_000).map(|x| x * x).sum::<f32>();
        let ratio = (energy(&processed[0]) / energy(&dry[0])).sqrt();
        assert!((ratio - soundcraft_dsp::db_to_gain(12.0)).abs() < 0.02, "{ratio}");
        assert!(h.state_mut().engine.undo());
        assert_eq!(render(h.state()), dry);
    }

    #[test]
    fn impulse_response_editor_announces_loaded_and_missing_media() {
        let _palette = crate::theme::lock_test_palette();
        let dir = std::env::temp_dir().join(format!("sc-ir-editor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Original response.wav");
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5, 0.0, 0.1]] };
        let options = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav);
        std::fs::write(&path, craft_audio::encode(&audio, &options).unwrap()).unwrap();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(path.clone()))), ..crate::Services::default() };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        let track = app.engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "convolution_reverb"})).unwrap();
        let insert = move |app: &SoundApp| app.engine.session().track(track).unwrap().mixer.inserts[0].clone().unwrap();
        let mut harness = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(620.0, 300.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                let current = insert(app);
                impulse_response(app, ui, track, 0, &current);
            },
            app,
        );
        harness.run_steps(2);
        harness.get_by_label("Load Impulse Response…").click();
        harness.run_steps(2);
        let loaded = harness.get_by_label("Loaded impulse response Original response");
        assert_eq!(loaded.accesskit_node().role(), egui::Role::Status);
        let source = insert(harness.state()).sample.unwrap();
        harness.state_mut().engine.session_mut().pool.remove(source);
        harness.run_steps(2);
        let missing = harness.get_by_label("Impulse response is missing");
        assert_eq!(missing.accesskit_node().live(), egui::accesskit::Live::Polite);
        harness.get_by_label("Clear Impulse Response").click();
        harness.run_steps(2);
        assert!(insert(harness.state()).sample.is_none());
        let _ = harness.get_by_label("No impulse response loaded");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn compressor_key_selector_connects_an_external_bus_and_restores_internal_detection() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let track = app.engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Mono, None);
        let key = app.engine.session_mut().add_bus("Envelope", ChannelFormat::Mono);
        app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": sidechain::COMPRESSOR})).unwrap();
        let mut harness = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(620.0, 300.0))
            .build_ui_state(move |ui, app: &mut SoundApp| compressor_key_input(app, ui, track, 0, sidechain::COMPRESSOR), app);
        harness.run_steps(2);
        let open_selector = |h: &Harness<'_, SoundApp>| {
            h.query_all_by_label("Key Input").find(|node| node.accesskit_node().role() == egui::Role::ComboBox).unwrap().click();
        };
        open_selector(&harness);
        harness.run_steps(2);
        harness.get_by_label("Envelope").click();
        harness.run_steps(2);
        assert_eq!(sidechain::insert_key(&harness.state().engine.session().edit, track, 0), Some(key));
        open_selector(&harness);
        harness.run_steps(2);
        harness.get_by_label("Internal Detector").click();
        harness.run_steps(2);
        assert_eq!(sidechain::insert_key(&harness.state().engine.session().edit, track, 0), None);
    }
}
