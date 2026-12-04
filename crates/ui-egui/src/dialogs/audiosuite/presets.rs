use crate::SoundApp;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

const SAVE: &str = "ui.offline_preset_save";
const LOAD: &str = "ui.offline_preset_load";
const FORMAT: &str = "soundcraft-offline-preset-v1";

fn directory(app: &SoundApp, process: &str) -> Option<PathBuf> {
    app.preset_dir.as_ref().map(|root| root.join(format!(".offline-{}", crate::preset_folder_name(process))))
}

fn supported(process: &str) -> bool {
    match process {
        "normalize" | "time_stretch" | "pitch_shift" | "speed_ramp" => true,
        _ => crate::mix_window::plugin_info(process).is_some_and(|info| !info.is_instrument && !info.params.is_empty()),
    }
}

fn parameters(process: &str, value: &Value) -> Option<BTreeMap<String, f32>> {
    let values: BTreeMap<String, f32> = serde_json::from_value(value.clone()).ok()?;
    if values.values().any(|value| !value.is_finite()) {
        return None;
    }
    let built_in = crate::mix_window::plugin_info(process);
    Some(
        values
            .into_iter()
            .filter_map(|(id, value)| {
                let value = if let Some(info) = built_in {
                    info.param(&id)?.clamp(value)
                } else {
                    match (process, id.as_str()) {
                        ("normalize", "target_db") => value.clamp(-24.0, 0.0),
                        ("time_stretch", "ratio") => value.clamp(0.25, 4.0),
                        ("pitch_shift", "semitones") => value.clamp(-24.0, 24.0),
                        ("speed_ramp", "change" | "selection" | "fades") => value.round().clamp(0.0, 1.0),
                        _ => return None,
                    }
                };
                Some((id, value))
            })
            .collect(),
    )
}

pub(crate) fn command(app: &SoundApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if !matches!(id, SAVE | LOAD) {
        return None;
    }
    Some(run(app, id, p))
}

fn run(app: &SoundApp, id: &str, p: &Value) -> Result<Value, String> {
    let text = crate::localization::text;
    let process =
        p["process"].as_str().filter(|process| supported(process)).ok_or_else(|| text("Choose an offline processor with parameters").to_owned())?;
    let dir = directory(app, process).ok_or_else(|| text("No preset directory is available").to_owned())?;
    let name = p["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.len() <= 120)
        .filter(|name| !matches!(*name, "." | "..") && !name.chars().any(|ch| ch.is_control() || r#"\/:*?"<>|"#.contains(ch)))
        .ok_or_else(|| text("Enter a valid preset name").to_owned())?;
    if id == SAVE {
        let params = parameters(process, &p["params"]).ok_or_else(|| text("Invalid offline preset parameters").to_owned())?;
        crate::panels::save_preset(&dir, name, &json!({"format": FORMAT, "process": process, "params": params}))
            .map_err(|_| text("Could not save the offline preset").to_owned())?;
        return Ok(json!({"name": name}));
    }
    if !std::fs::symlink_metadata(&dir).is_ok_and(|entry| entry.is_dir()) {
        return Err(text("Could not read the offline preset").into());
    }
    let path = dir.join(format!("{name}.json"));
    let value = std::fs::symlink_metadata(&path)
        .ok()
        .filter(|file| file.is_file() && file.len() <= 65_536)
        .and_then(|_| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(|preset| preset["format"] == FORMAT && preset["process"] == process)
        .and_then(|preset| parameters(process, &preset["params"]))
        .ok_or_else(|| text("Could not read the offline preset").to_owned())?;
    Ok(json!({"name": name, "params": value}))
}

pub(super) fn menu(app: &mut SoundApp, ui: &mut egui::Ui, process: &str, key: egui::Id, params: &mut BTreeMap<String, f32>) {
    let Some(dir) = directory(app, process).filter(|_| supported(process)) else { return };
    ui.horizontal_wrapped(|ui| {
        ui.menu_button(crate::localization::text("Offline Processor Presets"), |ui| {
            for name in crate::panels::preset_file_names(&dir) {
                if ui.button(&name).clicked() {
                    match app.run(LOAD, json!({"process": process, "name": name})) {
                        Ok(result) => {
                            if let Some(values) = parameters(process, &result["params"]) {
                                *params = values;
                            }
                        }
                        Err(error) => app.ui.status = crate::localization::error_text(&error),
                    }
                    ui.close();
                }
            }
        });
        let name_key = key.with("offline_preset_name");
        let mut name: String = ui.data(|data| data.get_temp(name_key)).unwrap_or_default();
        ui.horizontal(|ui| {
            crate::widgets::named_text_field(
                ui.add(egui::TextEdit::singleline(&mut name).desired_width(135.0).char_limit(120)),
                crate::localization::text("Preset name"),
            );
            if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(crate::localization::text("Save"))).clicked() {
                match app.run(SAVE, json!({"process": process, "name": name, "params": params})) {
                    Ok(_) => name.clear(),
                    Err(error) => app.ui.status = crate::localization::error_text(&error),
                }
            }
        });
        ui.data_mut(|data| data.insert_temp(name_key, name));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackId, TrackKind};

    fn app(profile: &std::path::Path) -> (SoundApp, TrackId) {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated offline source"));
        let sample_rate = session.sample_rate.hz();
        let pcm = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.4; 16_000]] };
        let audio = soundcraft_engine::io::add_source(&mut session, "Generated signal", pcm, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Offline region", audio, 0, 0, 16_000);
        let id = clip.id;
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "gain", "params": {"gain": -5.0}})).unwrap();
        app.run("edit.select", json!({"clips": [id]})).unwrap();
        app.preset_dir = Some(profile.to_path_buf());
        app.ui.audiosuite = Some("gain".into());
        (app, track)
    }

    fn dialog(app: SoundApp) -> Harness<'static, SoundApp> {
        Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(850.0, 670.0))
            .build_ui_state(|ui, app| super::super::audiosuite_window(app, ui.ctx()), app)
    }

    fn audio(app: &SoundApp, track: TrackId) -> Vec<f32> {
        let s = app.engine.session();
        let track = s.track(track).unwrap();
        assert_eq!(track.mixer.inserts[0].as_ref().unwrap().params["gain"], -5.0);
        let source = track.clips()[0].source().unwrap();
        s.pool.get(source).unwrap().buffer.channels[0].clone()
    }

    #[test]
    fn offline_preset_reopens_in_a_fresh_app_and_reproduces_the_render() {
        let _palette = crate::theme::lock_test_palette();
        let profile = std::env::temp_dir().join(format!("soundcraft-offline-preset-{}", std::process::id()));
        std::fs::create_dir_all(&profile).unwrap();
        let (first, track) = app(&profile);
        let mut h = dialog(first);
        let key = egui::Id::unique(("as_params", "gain".to_string()));
        h.ctx.data_mut(|data| data.insert_temp(key, BTreeMap::from([("gain".to_owned(), -18.0f32)])));
        h.run_steps(3);
        h.get_by_label("Preset name").click();
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::Text("Quiet render".into()));
        h.run_steps(2);
        h.get_by_label("Save").click();
        h.run_steps(2);
        assert!(profile.join(".offline-gain/Quiet render.json").is_file(), "{}", h.state().ui.status);
        h.get_by_label("Render").click();
        h.run_steps(2);
        let reference = audio(h.state(), track);
        assert!(reference[14_000] > 0.03 && reference[14_000] < 0.08);
        drop(h);

        let (fresh, track) = app(&profile);
        let mut h = dialog(fresh);
        h.run_steps(3);
        h.get_by_label("Offline Processor Presets").click();
        h.run_steps(2);
        h.get_by_label("Quiet render").click();
        h.run_steps(2);
        h.get_by_label("Render").click();
        h.run_steps(2);
        assert_eq!(audio(h.state(), track), reference);
        assert!(!profile.join("gain").exists());
        std::fs::remove_dir_all(profile).unwrap();
    }
}
