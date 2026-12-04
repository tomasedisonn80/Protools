use super::{SoundApp, Value, json};

mod presets;
pub(crate) use presets::command as offline_preset_command;

/// The speed ramp's choices in the AudioSuite window: param id, label, default, and (value, name) pairs.
pub(super) const SPEED_RAMP_CHOICES: [(&str, &str, f32, &[(f32, &str)]); 3] = [
    ("change", "Change", 0.0, &[(0.0, "Slow Down"), (1.0, "Speed Up")]),
    ("selection", "Selection", 0.0, &[(0.0, "Fit To"), (1.0, "Extend")]),
    ("fades", "Fades", 1.0, &[(1.0, "On"), (0.0, "Off")]),
];

pub(crate) fn audiosuite_window_id() -> egui::Id {
    egui::Id::unique("offline_process_window")
}

fn reverse_effect_checkbox(ui: &mut egui::Ui, key: egui::Id, process: &str) -> bool {
    if !soundcraft_engine::cmd::audio_process_supports_reverse(process) {
        return false;
    }
    let key = key.with("reverse_effect");
    let mut reverse = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    ui.checkbox(&mut reverse, crate::localization::text("Reverse effect"));
    ui.data_mut(|data| data.insert_temp(key, reverse));
    reverse
}

fn processing_scope(ui: &mut egui::Ui, process: &str) -> (bool, bool, f64) {
    if !soundcraft_engine::cmd::audio_process_supports_handles(process) {
        return (false, false, 0.0);
    }
    let continuous_key = egui::Id::unique("audiosuite_continuous_selection");
    let mut continuous = ui.data(|data| data.get_temp::<bool>(continuous_key)).unwrap_or(false);
    ui.checkbox(&mut continuous, crate::localization::text("Continuous selection"));
    ui.data_mut(|data| data.insert_temp(continuous_key, continuous));
    if continuous {
        return (true, false, 0.0);
    }
    let key = egui::Id::unique("audiosuite_whole_source");
    let mut whole_source = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    ui.checkbox(&mut whole_source, crate::localization::text("Whole source"));
    ui.data_mut(|data| data.insert_temp(key, whole_source));
    if whole_source {
        return (false, true, 0.0);
    }
    let handle_key = egui::Id::unique("audiosuite_handle_seconds");
    let mut handle_seconds = ui.data(|data| data.get_temp::<f64>(handle_key)).unwrap_or_default();
    ui.horizontal(|ui| {
        let label = ui.label(crate::localization::text("Handle length (seconds)"));
        ui.add(egui::DragValue::new(&mut handle_seconds).range(0.0..=60.0).speed(0.01).fixed_decimals(3)).labelled_by(label.id);
    });
    ui.data_mut(|data| data.insert_temp(handle_key, handle_seconds));
    (false, false, handle_seconds)
}

fn retain_tails_checkbox(ui: &mut egui::Ui, key: egui::Id, process: &str, compatible: bool) -> bool {
    if !soundcraft_engine::cmd::audio_process_supports_reverse(process) {
        return false;
    }
    let key = key.with("retain_tails");
    let mut retain = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    ui.add_enabled(compatible, egui::Checkbox::new(&mut retain, crate::localization::text("Retain tails in selection")));
    ui.data_mut(|data| data.insert_temp(key, retain));
    compatible && retain
}

fn editable_gain_checkbox(ui: &mut egui::Ui, process: &str, compatible: bool) -> bool {
    if !soundcraft_engine::cmd::audio_process_supports_handles(process) {
        return false;
    }
    let key = egui::Id::unique("audiosuite_keep_clip_gain");
    let mut preserve = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    ui.add_enabled(compatible, egui::Checkbox::new(&mut preserve, crate::localization::text("Keep clip gain editable")));
    ui.data_mut(|data| data.insert_temp(key, preserve));
    compatible && preserve
}

fn stereo_pair_tracks(app: &SoundApp, ui: &mut egui::Ui, process: &str, compatible: bool) -> Option<[soundcraft_model::TrackId; 2]> {
    use soundcraft_model::{ChannelFormat, TrackKind};

    if !soundcraft_engine::cmd::audio_process_supports_handles(process) {
        return None;
    }
    let s = app.engine.session();
    let selected: Vec<_> = s.tracks.iter().filter(|track| s.edit.selected_tracks.contains(&track.id)).collect();
    let mono_audio = |track: &&soundcraft_model::Track| track.kind == TrackKind::Audio && track.format == ChannelFormat::Mono;
    let enabled = compatible && !s.edit.selection.is_empty() && selected.len() == 2 && selected.iter().all(mono_audio);
    let key = egui::Id::unique("audiosuite_stereo_pair");
    let mut stereo = enabled && ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    let control = egui::Checkbox::new(&mut stereo, crate::localization::text("Process mono tracks as a stereo pair"));
    if ui
        .add_enabled(enabled, control)
        .on_disabled_hover_text(crate::localization::text("Select a range on exactly two mono audio tracks."))
        .changed()
    {
        ui.data_mut(|data| data.insert_temp(key, stereo));
    }
    let &[left, right] = selected.as_slice() else { return None };
    if !stereo {
        return None;
    }
    ui.label(crate::localized_format!("Left channel {}", left.name));
    ui.label(crate::localized_format!("Right channel {}", right.name));
    Some([left.id, right.id])
}

fn all_occurrences_checkbox(ui: &mut egui::Ui, process: &str, compatible: bool) -> bool {
    if !soundcraft_engine::cmd::audio_process_supports_handles(process) {
        return false;
    }
    let key = egui::Id::unique("audiosuite_all_occurrences");
    let mut all = compatible && ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    let checkbox = egui::Checkbox::new(&mut all, crate::localization::text("All matching occurrences"));
    if ui.add_enabled(compatible, checkbox).changed() {
        ui.data_mut(|data| data.insert_temp(key, all));
    }
    all
}

fn occurrence_targets(app: &SoundApp, options: &mut Value) {
    options["all_occurrences"] = json!(true);
    if let Some(list) = &app.clip_list_selection {
        let (clips, source) = list.offline_targets();
        options["clips"] = json!(clips);
        options["sources"] = json!(source.into_iter().collect::<Vec<_>>());
    } else {
        let selected = &app.engine.session().edit.selected_sources;
        if !selected.is_empty() {
            options["sources"] = json!(selected);
        }
    }
}

fn shared_normalization_checkbox(ui: &mut egui::Ui, key: egui::Id, process: &str, compatible: bool) -> bool {
    if process != "normalize" {
        return false;
    }
    let key = key.with("normalize_scope");
    let mut shared = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    ui.add_enabled(compatible, egui::Checkbox::new(&mut shared, crate::localization::text("Analyze clips together")));
    ui.data_mut(|data| data.insert_temp(key, shared));
    compatible && shared
}

/// Process-parameter window for the chosen AudioSuite process, with its controls and Render action.
pub(super) fn audiosuite_window(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(process) = app.ui.audiosuite.clone() else { return };
    let mut open = true;
    let info = crate::mix_window::plugin_info(&process);
    let hosted = soundcraft_mix::is_third_party(&process);
    let title = info.map_or_else(|| process.replace('_', " "), |p| p.name.to_string());
    egui::Window::new(format!("AudioSuite · {title}")).id(audiosuite_window_id()).open(&mut open).default_width(360.0).show(ctx, |ui| {
        let key = egui::Id::unique(("as_params", process.clone()));
        let mut params: std::collections::BTreeMap<String, f32> = ui.ctx().memory(|m| m.data.get_temp(key)).unwrap_or_default();
        if let Some(info) = info {
            for p in info.params {
                let v = params.entry(p.id.to_string()).or_insert(p.default);
                let mut wide = f64::from(*v);
                crate::widgets::FineSlider::new(&mut wide, f64::from(p.min)..=f64::from(p.max))
                    .text(if hosted { p.name } else { crate::localization::text(p.name) })
                    .default_value(f64::from(p.default))
                    .show(ui);
                *v = wide as f32;
            }
        } else {
            match process.as_str() {
                "normalize" => {
                    let v = params.entry("target_db".into()).or_insert(-0.1);
                    let mut wide = f64::from(*v);
                    crate::widgets::FineSlider::new(&mut wide, -24.0..=0.0).text(crate::localization::text("Peak dB")).default_value(-0.1).show(ui);
                    *v = wide as f32;
                }
                "time_stretch" => {
                    let v = params.entry("ratio".into()).or_insert(1.0);
                    let mut wide = f64::from(*v);
                    crate::widgets::FineSlider::new(&mut wide, 0.25..=4.0)
                        .text(crate::localization::text("Length ratio"))
                        .default_value(1.0)
                        .show(ui);
                    *v = wide as f32;
                }
                "pitch_shift" => {
                    let v = params.entry("semitones".into()).or_insert(0.0);
                    let mut wide = f64::from(*v);
                    crate::widgets::FineSlider::new(&mut wide, -24.0..=24.0).text(crate::localization::text("Semitones")).default_value(0.0).show(ui);
                    *v = wide as f32;
                }
                "speed_ramp" => {
                    for (id, label, default, choices) in SPEED_RAMP_CHOICES {
                        let v = params.entry(id.to_string()).or_insert(default);
                        ui.horizontal(|ui| {
                            ui.label(crate::localization::text(label));
                            for &(value, name) in choices {
                                ui.radio_value(v, value, crate::localization::text(name));
                            }
                        });
                    }
                }
                _ => {
                    ui.label(crate::localization::text("No parameters."));
                }
            }
        }
        presets::menu(app, ui, &process, key, &mut params);
        ui.ctx().memory_mut(|m| m.data.insert_temp(key, params.clone()));
        let (continuous, whole_source, handle_seconds) = processing_scope(ui, &process);
        let reverse_effect = reverse_effect_checkbox(ui, key, &process);
        let retain_tails = retain_tails_checkbox(ui, key, &process, !continuous && !whole_source && handle_seconds == 0.0 && !reverse_effect);
        let stereo_pair = stereo_pair_tracks(app, ui, &process, !continuous && !whole_source && handle_seconds == 0.0 && !retain_tails);
        let playlist_key = egui::Id::unique("audiosuite_use_in_playlist");
        let mut use_in_playlist = ui.ctx().data(|data| data.get_temp::<bool>(playlist_key)).unwrap_or(true);
        ui.checkbox(&mut use_in_playlist, crate::localization::text("Use in playlist"));
        ui.ctx().data_mut(|data| data.insert_temp(playlist_key, use_in_playlist));
        let all_occurrences = all_occurrences_checkbox(
            ui,
            &process,
            use_in_playlist && !continuous && !whole_source && handle_seconds == 0.0 && !retain_tails && stereo_pair.is_none(),
        );
        let preserve_clip_gain = editable_gain_checkbox(ui, &process, !continuous && stereo_pair.is_none() && !all_occurrences && use_in_playlist);
        let shared_normalization = shared_normalization_checkbox(ui, key, &process, !continuous && stereo_pair.is_none() && !all_occurrences);
        let hint = if continuous && !use_in_playlist {
            crate::localization::text("Adds one file per selected audio track to the Clip List.")
        } else if continuous {
            crate::localization::text("Renders the entire edit range on each selected audio track.")
        } else if !use_in_playlist {
            crate::localization::text("Adds the processed audio to the Clip List for later use.")
        } else if soundcraft_dsp::is_generator(&process) {
            crate::localization::text("Fills the selection on the selected tracks with a new clip.")
        } else {
            crate::localization::text("Processes the selected clips and replaces them with rendered audio.")
        };
        ui.label(egui::RichText::new(hint).small());
        let mut targets = json!({});
        if all_occurrences {
            occurrence_targets(app, &mut targets);
        }
        let options = || {
            let p: serde_json::Map<String, Value> = params.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let mut options = targets.clone();
            options["process"] = json!(process);
            options["params"] = Value::Object(p);
            options["handle_seconds"] = json!(handle_seconds);
            options["reverse_effect"] = json!(reverse_effect);
            options["use_in_playlist"] = json!(use_in_playlist);
            options["continuous"] = json!(continuous);
            options["whole_source"] = json!(whole_source);
            options["retain_tails"] = json!(retain_tails);
            options["preserve_clip_gain"] = json!(preserve_clip_gain);
            if shared_normalization {
                options["normalize_scope"] = json!("selection");
            }
            if let Some(tracks) = stereo_pair {
                options["stereo_pair"] = json!(true);
                options["tracks"] = json!(tracks);
            }
            options
        };
        let available = app.player.as_ref().is_some_and(|player| !player.silent);
        let bypass_key = key.with("preview_bypass");
        let mut bypass = ui.ctx().data(|data| data.get_temp::<bool>(bypass_key)).unwrap_or(false);
        if ui.add_enabled(available, egui::Checkbox::new(&mut bypass, crate::localization::text("Preview Bypass"))).changed() {
            ui.ctx().data_mut(|data| data.insert_temp(bypass_key, bypass));
            let _ = app.run("audiosuite.preview_bypass", json!({"value": bypass}));
        }
        ui.horizontal(|ui| {
            let audition = ui.add_enabled(available, egui::Button::new(crate::localization::text("Audition")));
            if audition.on_disabled_hover_text(crate::localization::text("No audio output is available for audition.")).clicked() {
                let mut options = options();
                options["bypass"] = json!(bypass);
                let _ = app.run("audiosuite.preview", options);
            }
            let active = app.player.as_ref().is_some_and(|player| player.offline_preview_active());
            if ui.add_enabled(active, egui::Button::new(crate::localization::text("Stop Audition"))).clicked() {
                let _ = app.run("audiosuite.stop_preview", json!({}));
            }
            if ui.button(egui::RichText::new(crate::localization::text("Render")).strong()).clicked() {
                if let Some(player) = &app.player {
                    player.stop_offline_preview();
                }
                let _ = app.run("audiosuite.process", options());
            }
        });
    });
    if !open {
        app.ui.audiosuite = None;
        if let Some(player) = &app.player {
            player.stop_offline_preview();
        }
    }
}

pub(crate) fn hosted_effect_menu(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.menu_button(crate::localization::text("Hosted Effects"), |ui| {
        ui.horizontal(|ui| {
            if ui.button(crate::localization::text("Scan CLAP")).clicked() {
                let _ = app.run("engine.clap_plugins", json!({"rescan": true}));
            }
            if ui.button(crate::localization::text("Scan VST3")).clicked() {
                let _ = app.run("engine.vst3_plugins", json!({"rescan": true}));
            }
        });
        let clap = soundcraft_clap_host::cached().unwrap_or_default();
        let vst3 = soundcraft_vst3_host::cached().unwrap_or_default();
        let mut effects = clap
            .into_iter()
            .filter(|plugin| !plugin.is_instrument)
            .map(|plugin| (plugin.name, plugin.id, "CLAP"))
            .chain(vst3.into_iter().filter(|plugin| !plugin.is_instrument).map(|plugin| (plugin.name, plugin.id, "VST3")))
            .collect::<Vec<_>>();
        effects.sort_by(|a, b| a.0.cmp(&b.0));
        if effects.is_empty() {
            ui.label(crate::localization::text("No hosted effects found."));
        }
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            for (name, id, format) in effects {
                if ui.button(format!("{name} · {format}")).clicked() {
                    if app.ui.audiosuite.as_deref() != Some(id.as_str())
                        && let Some(player) = &app.player
                    {
                        player.stop_offline_preview();
                    }
                    app.ui.audiosuite = Some(id);
                    ui.close();
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui::vec2;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, Fade, FadeShape, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn normalize_together_uses_one_peak_for_separate_exported_clips() {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Normalization fixture"));
        let rate = s.sample_rate.hz();
        let clips: Vec<_> = [("Loud", 0.8, 0), ("Quiet", -0.2, 2_000)]
            .into_iter()
            .map(|(name, peak, start)| {
                let mut pcm = vec![0.0; 1_000];
                pcm[70] = peak;
                let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![pcm] };
                let source = soundcraft_engine::io::add_source(&mut s, name, audio, None, FileFormat::Wav);
                let id = s.new_clip_id();
                soundcraft_engine::edit::place_clip(&mut s, track, Clip::audio(id, name, source, 0, start, 1_000));
                id
            })
            .collect();
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("edit.select", json!({"clips": clips})).unwrap();
        let dry = app.engine.session_arc();
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Normalize");
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(1_400.0, 900.0))
            .build_ui_state(|ui, app| audiosuite_window(app, ui.ctx()), app);
        h.run_steps(4);
        h.get_by_role_and_label(Role::CheckBox, "Use in playlist").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::CheckBox, "Analyze clips together").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::CheckBox, "Analyze clips together").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").click();
        h.run_steps(3);
        let staged = h.state().engine.session();
        assert_eq!(staged.tracks, dry.tracks);
        assert_eq!(staged.sources.len(), dry.sources.len() + 4);

        let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-normalize-scope").unwrap();
        let path = folder.join("Normalize.scraft");
        soundcraft_engine::io::save_session(&mut h.state_mut().engine, path.to_str().unwrap()).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session(&mut reopened, &path).unwrap();
        let s = reopened.session();
        let outputs = &s.sources[dry.sources.len()..];
        assert_eq!(outputs.len(), 4);
        for pair in outputs.chunks_exact(2) {
            assert_ne!(pair[0].path, pair[1].path);
        }
        let target = 10_f32.powf(-0.1 / 20.0);
        for (source, value) in outputs.iter().zip([target, -target / 4.0, target, -target]) {
            let path = &source.path;
            assert!(folder.join(path).is_file());
            let pcm = &s.pool.get(source.id).unwrap().buffer.channels[0];
            assert_eq!(pcm.len(), 1_000);
            assert!((pcm[70] - value).abs() < 1e-5, "{path}: {} vs {value}", pcm[70]);
            assert!(pcm.iter().enumerate().all(|(i, value)| i == 70 || *value == 0.0));
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn audition_monitors_the_offline_effect_then_returns_to_the_playing_session() {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Audition fixture"));
        let rate = session.sample_rate.hz();
        let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.4; 24_000], vec![0.2; 24_000]] };
        let source = soundcraft_engine::io::add_source(&mut session, "Synthesized audition signal", audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Audition region", source, 0, 0, 24_000);
        let id = clip.id;
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let engine = soundcraft_engine::Engine::new(session);
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.run("edit.select", json!({"clips": [id.0]})).unwrap();
        let snapshot = app.engine.session_arc();
        let undo = app.engine.undo_history().len();
        let player = app.player.as_ref().unwrap();
        player.play(0, None, None);
        let mut output = vec![0.0; 512];
        callback(&mut output);
        assert!(output.chunks_exact(2).any(|frame| frame[0] > 0.3));
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Invert");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app| {
                app.handle_transport(0.0);
                audiosuite_window(app, ui.ctx());
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "Audition").click();
        h.run_steps(3);
        callback(&mut output);
        assert!(output.chunks_exact(2).skip(64).all(|frame| frame[0] < -0.3 && frame[1] < -0.1));
        h.get_by_role_and_label(Role::Button, "Stop Audition").click();
        h.run_steps(3);
        callback(&mut output);
        assert!(output.chunks_exact(2).all(|frame| frame[0] > 0.3 && frame[1] > 0.1));
        assert_eq!(h.state().engine.session(), snapshot.as_ref());
        assert_eq!(h.state().engine.undo_history().len(), undo);
        assert!(h.state().player.as_ref().unwrap().position() >= 3 * 256);
    }

    #[test]
    fn preview_bypass_switches_both_ways_and_a_dry_audition_still_renders_the_effect() {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Comparison fixture"));
        let rate = session.sample_rate.hz();
        let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.4; 4_096], vec![0.2; 4_096]] };
        let source = soundcraft_engine::io::add_source(&mut session, "Original generated stereo", audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Comparison region", source, 0, 900, 4_096);
        let id = clip.id;
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let engine = soundcraft_engine::Engine::new(session);
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.run("edit.select", json!({"clips": [id.0]})).unwrap();
        let snapshot = app.engine.session_arc();
        let undo = app.engine.undo_history().len();
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Invert");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app| {
                app.handle_transport(0.0);
                audiosuite_window(app, ui.ctx());
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "Audition").click();
        h.run_steps(3);
        let mut output = vec![0.0; 512];
        callback(&mut output);
        assert!(output.chunks_exact(2).skip(64).all(|frame| frame[0] < -0.3 && frame[1] < -0.1));
        for expected_polarity in [1.0, -1.0, 1.0] {
            h.get_by_role_and_label(Role::CheckBox, "Preview Bypass").click();
            h.run_steps(2);
            callback(&mut output);
            assert!(output.chunks_exact(2).all(|frame| frame[0] * expected_polarity > 0.3 && frame[1] * expected_polarity > 0.1));
            assert_eq!(h.state().engine.session(), snapshot.as_ref());
            assert_eq!(h.state().engine.undo_history().len(), undo);
        }
        h.get_by_role_and_label(Role::Button, "Render").click();
        h.run_steps(3);
        let engine = &h.state().engine;
        assert_eq!(engine.session().edit.selection, snapshot.edit.selection);
        let result = engine.session().find_clip(id).unwrap().1.source().unwrap();
        assert_ne!(result, source);
        assert!(engine.session().pool.get(result).unwrap().buffer.channels[0].iter().all(|sample| *sample < -0.3));
        assert_eq!(engine.undo_history().len(), undo + 1);
    }

    fn continuous_delay_fixture() -> (SoundApp, soundcraft_model::TrackId, Clip, Range) {
        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Delay fixture"));
        let source = |s: &mut Session, name: &str, at: usize, value: f32| {
            let mut pcm = vec![0.0; 1_024];
            pcm[at] = value;
            soundcraft_engine::io::add_source(s, name, craft_audio::AudioBuffer { sample_rate: rate, channels: vec![pcm] }, None, FileFormat::Wav)
        };
        let a = source(&mut s, "First impulse", 64, 0.8);
        let b = source(&mut s, "Second impulse", 128, -0.5);
        let first = Clip::audio(s.new_clip_id(), "First", a, 0, 5_200, 1_024);
        let second = Clip::audio(s.new_clip_id(), "Second", b, 0, 19_000, 1_024);
        let outside = Clip::audio(s.new_clip_id(), "Outside", b, 0, 35_000, 1_024);
        for clip in [first, second, outside.clone()] {
            soundcraft_engine::edit::place_clip(&mut s, track, clip);
        }
        let range = Range::new(4_000, 34_000);
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("edit.select", json!({"tracks": [track.0], "start": range.start, "end": range.end})).unwrap();
        (app, track, outside, range)
    }

    #[test]
    fn continuous_audiosuite_delay_carries_the_first_clip_into_the_gap_and_keeps_exact_selection_bounds() {
        for use_in_playlist in [true, false] {
            let (mut app, track, outside, range) = continuous_delay_fixture();
            let before = app.engine.session_arc();
            let history = app.engine.undo_history().len();
            crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Delay > Mod Delay III");
            let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
                |ui, app| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                app,
            );
            h.run_steps(4);
            h.get_by_role_and_label(Role::CheckBox, "Continuous selection").hover();
            h.run_steps(2);
            h.get_by_role_and_label(Role::CheckBox, "Continuous selection").click();
            h.run_steps(2);
            assert!(h.query_by_label("Handle length (seconds)").is_none());
            if !use_in_playlist {
                h.get_by_role_and_label(Role::CheckBox, "Use in playlist").hover();
                h.run_steps(2);
                h.get_by_role_and_label(Role::CheckBox, "Use in playlist").click();
                h.run_steps(2);
            }
            h.get_by_role_and_label(Role::Button, "Render").hover();
            h.run_steps(2);
            h.get_by_role_and_label(Role::Button, "Render").click();
            h.run_steps(2);

            let s = h.state().engine.session();
            assert_eq!(s.edit.selection, range);
            assert_eq!(s.sources.len(), before.sources.len() + 1);
            let source = s.sources.last().unwrap().id;
            let pcm = &s.pool.get(source).unwrap().buffer.channels[0];
            assert_eq!(pcm.len(), range.len() as usize);
            assert!(pcm[..1_264].iter().all(|sample| *sample == 0.0), "the head of the selection is silent");
            assert!(pcm[13_264] > 0.12, "the first delay repeat carries into the internal gap");
            assert!(pcm[25_264] > 0.025, "the feedback continues after the second clip");
            assert!(pcm[27_128] < -0.08, "the second clip has its own repeat in the trailing selection");
            if use_in_playlist {
                let [rendered, untouched] = s.track(track).unwrap().clips() else {
                    panic!("expected one processed clip and the original outside clip")
                };
                assert_eq!((rendered.range(), rendered.source(), rendered.source_offset()), (range, Some(source), 0));
                assert_eq!(untouched, &outside);
                assert_eq!(soundcraft_mix::render_clips(s, track, range)[0], *pcm);
            } else {
                assert_eq!(s.tracks, before.tracks);
                assert_eq!(s.edit, before.edit);
                assert_eq!(s.clips_using(source).count(), 0);
            }
            assert_eq!(h.state().engine.undo_history().len(), history + 1);
            assert!(h.state_mut().engine.undo());
            assert_eq!(h.state().engine.session(), before.as_ref());
        }
    }

    #[test]
    fn audio_render_can_add_a_reusable_file_without_replacing_the_selected_clip() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Source only"));
        let inputs: Vec<Vec<f32>> = vec![(0..2_000).map(|i| (i as f32 * 0.02).sin() * 0.3).collect(), vec![0.4; 2_000]];
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original audio",
            craft_audio::AudioBuffer { sample_rate: rate, channels: inputs.clone() },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Reusable edit", source, 200, 4_800, 1_200);
        let id = clip.id;
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("edit.select", json!({"clips": [id.0]})).unwrap();
        let before = app.engine.session_arc();
        let history = app.engine.undo_history().len();
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Invert");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(Role::CheckBox, "Use in playlist").hover();
        h.run_steps(2);
        h.get_by_role_and_label(Role::CheckBox, "Use in playlist").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").hover();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").click();
        h.run_steps(2);

        let rendered = h.state().engine.session_arc();
        assert_eq!(rendered.tracks, before.tracks);
        assert_eq!(rendered.edit, before.edit);
        assert_eq!(rendered.pool.get(source).unwrap().buffer.channels, inputs);
        assert_eq!(rendered.sources.len(), before.sources.len() + 1);
        let wet = rendered.sources.last().unwrap();
        let wet_id = wet.id;
        let expected: Vec<Vec<_>> = inputs.iter().map(|channel| channel[200..1_400].iter().map(|sample| -*sample).collect()).collect();
        assert_eq!(rendered.pool.get(wet_id).unwrap().buffer.channels, expected);
        assert_eq!(rendered.clips_using(wet_id).count(), 0);
        assert_eq!(h.state().engine.undo_history().len(), history + 1);

        let (bundle, _) = soundcraft_engine::io::session_bundle(&rendered).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session_bytes(&mut reopened, "Reusable.scraftz", &bundle).unwrap();
        assert_eq!(reopened.session().clips_using(wet_id).count(), 0);
        assert_eq!(reopened.session().pool.get(wet_id).unwrap().buffer.channels, expected);

        h.state_mut().run("window.close", json!({})).unwrap();
        h.run_steps(3);
        let label = format!("Whole file {} (2ch)", wet.name);
        h.get_by_label(&label).hover();
        h.run_steps(2);
        h.get_by_label(&label).click_secondary();
        h.run_steps(3);
        h.get_by_label("Place on New Track").hover();
        h.run_steps(2);
        h.get_by_label("Place on New Track").click();
        h.run_steps(2);
        let s = h.state().engine.session();
        assert_eq!(s.find_clip(id).unwrap().1, &clip);
        assert_eq!(s.tracks.len(), before.tracks.len() + 1);
        let target = s.tracks.last().unwrap();
        let placed = &target.clips()[0];
        assert_eq!((placed.source(), placed.source_offset(), placed.length), (Some(wet_id), 0, 1_200));
        assert_eq!(soundcraft_mix::render_clips(s, target.id, placed.range()), expected);
        assert!(h.state_mut().engine.undo());
        assert_eq!(h.state().engine.session(), rendered.as_ref());
        assert!(h.state_mut().engine.undo());
        assert_eq!(h.state().engine.session(), before.as_ref());
    }

    #[test]
    fn rendered_audiosuite_handles_can_be_exposed_by_both_trim_edges() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Handles"));
        let samples: Vec<_> = (0..16_000).map(|i| 0.1 + (i % 997) as f32 / 997.0 * 0.5).collect();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original audio",
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples.clone()] },
            None,
            FileFormat::Wav,
        );
        let mut clip = Clip::audio(s.new_clip_id(), "Interior edit", source, 3_600, 15_000, 4_800);
        clip.fade_in = Fade { len: 64, shape: FadeShape::Linear, curvature: 0.0 };
        clip.fade_out = clip.fade_in;
        let id = clip.id;
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("edit.select", json!({"clips": [id.0]})).unwrap();
        let before = app.engine.session_arc();
        let history = app.engine.undo_history().len();
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Invert");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(Role::SpinButton, "Handle length (seconds)").set_value_accesskit(0.05);
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").hover();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").click();
        h.run_steps(2);

        let rendered = h.state().engine.session_arc();
        let after = rendered.find_clip(id).unwrap().1;
        assert_eq!(after.range(), clip.range());
        assert_eq!((after.fade_in, after.fade_out), (clip.fade_in, clip.fade_out));
        assert_eq!(after.source_offset(), 2_400);
        let wet = after.source().unwrap();
        assert_ne!(wet, source);
        assert_eq!(rendered.pool.get(source).unwrap().buffer.channels[0], samples);
        let expected: Vec<_> = samples[1_200..10_800].iter().map(|x| -*x).collect();
        assert_eq!(rendered.pool.get(wet).unwrap().buffer.channels[0], expected);
        assert_eq!(h.state().engine.undo_history().len(), history + 1);

        let range = Range::new(12_600, 22_200);
        let app = h.state_mut();
        app.run("edit.trim_clip", json!({"clip": id.0, "start": range.start, "end": range.end})).unwrap();
        let s = app.engine.session();
        let expanded = s.find_clip(id).unwrap().1;
        assert_eq!(expanded.range(), range);
        assert_eq!(expanded.source(), Some(wet));
        let audible = soundcraft_mix::render_clips(s, track, range);
        assert_eq!(&audible[0][64..expected.len() - 64], &expected[64..expected.len() - 64]);
        assert!(app.engine.undo());
        assert_eq!(app.engine.session(), rendered.as_ref());
        assert!(app.engine.undo());
        assert_eq!(app.engine.session(), before.as_ref());
    }
}
