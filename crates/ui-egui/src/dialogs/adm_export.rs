//! Program settings source in the ADM master and re-render export dialog.

use crate::{SoundApp, localization::text};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Source {
    #[default]
    Defaults,
    Current,
    Previous,
}

#[derive(Clone, Debug, Default)]
pub struct AdmExport {
    source: Source,
    previous: String,
}

impl AdmExport {
    pub(super) fn form(&mut self, app: &mut SoundApp, ui: &mut egui::Ui, cmd: &str, path: &mut String, enter: bool) -> Option<(String, Value)> {
        ui.label(text("Program metadata source"));
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.source, Source::Defaults, text("Standard program defaults"));
            ui.radio_value(&mut self.source, Source::Current, text("Current renderer settings"));
            ui.add_enabled_ui(!cfg!(target_arch = "wasm32"), |ui| {
                ui.radio_value(&mut self.source, Source::Previous, text("Previous ADM master"));
            });
        });
        if self.source == Source::Previous {
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut self.previous).desired_width(320.0));
                crate::widgets::named_text_field(field, text("Previous ADM master path"));
                if ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(text("Choose previous master…"))).clicked()
                    && let Some(picked) = app.services.pick_open.as_ref().and_then(|pick| pick("file.adm_program_metadata", &["wav", "bw64"]))
                {
                    match super::unicode(&picked) {
                        Ok(path) => self.previous = path.to_owned(),
                        Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                    }
                }
            });
        }
        let prior = self.previous.trim();
        let metadata = match self.source {
            Source::Defaults => Some(json!({"source":"defaults"})),
            Source::Current => Some(json!({"source":"current_renderer"})),
            Source::Previous => (!prior.is_empty()).then(|| json!({"source":"previous_master", "path":prior})),
        };
        ui.add_enabled_ui(metadata.is_some(), |ui| super::path_prompt_form(app, ui, cmd, path, "path", enter && metadata.is_some()))
            .inner
            .zip(metadata)
            .map(|((cmd, mut params), metadata)| {
                params["program_metadata"] = metadata;
                (cmd, params)
            })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_model::{
        ChannelFormat, Clip, FileFormat, Session, TrackKind,
        object_presentation::HeadphoneRender,
        renderer_monitor::{Downmix, Profile},
    };
    use std::path::Path;

    fn session(name: &str, profile: Profile, with_object: bool) -> Session {
        let mut s = Session::default();
        s.name = name.into();
        profile.store(&mut s.edit);
        let bed = s.add_track(TrackKind::Audio, ChannelFormat::Surround51, Some(if with_object { "Authored bed" } else { "Donor bed" }));
        let mut tracks = vec![(bed, 6)];
        if with_object {
            let object = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Authored object"));
            s.edit.set_flag(&format!("object.{object}"), true);
            HeadphoneRender::store(&mut s.edit, object, Some(HeadphoneRender { bypass: true, direct_to_reverberant_db: -12.0 }));
            let parameter = soundcraft_model::AutoParam::parse(soundcraft_model::surround_automation::SurroundLane::LeftRight.id()).unwrap();
            let lane = s.track_mut(object).unwrap().lane_mut(&parameter);
            lane.set_point(0, -0.4);
            lane.set_point(800, 0.6);
            tracks.push((object, 1));
        }
        for (track, width) in tracks.iter().copied() {
            let generated = (0..width).map(|ch| (0..1024).map(|i| (ch + 1) as f32 * (i % 37) as f32 / 2048.0).collect()).collect();
            let source = soundcraft_engine::io::add_source(
                &mut s,
                "Generated",
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: generated },
                None,
                FileFormat::Wav,
            );
            let clip = Clip::audio(s.new_clip_id(), "Generated", source, 0, 0, 1024);
            soundcraft_engine::edit::place_clip(&mut s, track, clip);
        }
        s.edit.selected_tracks = tracks.into_iter().map(|(id, _)| id).collect();
        s.edit.selection = soundcraft_time::Range::new(0, 1024);
        s
    }

    fn chunk<'a>(wave: &'a [u8], name: &[u8; 4]) -> &'a [u8] {
        assert_eq!(&wave[..4], b"BW64");
        assert_eq!(&wave[12..16], b"ds64");
        let mut at = 12;
        while at + 8 <= wave.len() {
            let tag = &wave[at..at + 4];
            let size = u32::from_le_bytes(wave[at + 4..at + 8].try_into().unwrap());
            let len = if size == u32::MAX && tag == b"data" { u64::from_le_bytes(wave[28..36].try_into().unwrap()) as usize } else { size as usize };
            let body = &wave[at + 8..at + 8 + len];
            if tag == name {
                return body;
            }
            at += 8 + len + (len & 1);
        }
        panic!("missing chunk {name:?}");
    }

    #[test]
    fn adm_export_dialog_switches_program_settings_without_replacing_session_scene() {
        let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-program-metadata").unwrap();
        let previous = dir.join("Donor.wav");
        let profile = Profile { downmix: Downmix::Binaural, trim_db: [-4.0, -6.0, 3.0, -8.0] };
        let old_profile = Profile { downmix: Downmix::FrontPair, trim_db: [-2.0, 1.0, -3.0, 5.0] };
        let mut donor = Engine::new(session("Prior session", old_profile, false));
        donor.execute("file.export_adm", &json!({"path":previous, "program_metadata":{"source":"current_renderer"}})).unwrap();
        let previous_bytes = std::fs::read(&previous).unwrap();
        let authored = session("Authored scene", profile, true);
        let legacy = dir.join("Legacy.wav");
        Engine::new(authored.clone()).execute("file.export_adm", &json!({"path":legacy})).unwrap();
        let baseline = std::fs::read(&legacy).unwrap();
        for (label, name, expected) in [
            ("Standard program defaults", "Default", Profile::default()),
            ("Current renderer settings", "Current", profile),
            ("Previous ADM master", "Previous", old_profile),
        ] {
            let target = dir.join(format!("{name}.wav"));
            let save = target.clone();
            let input = previous.clone();
            let services = crate::Services {
                pick_save: Some(Box::new(move |purpose, _| {
                    assert_eq!(purpose, "file.export_adm_bundle");
                    Some(save.clone())
                })),
                pick_open: Some(Box::new(move |purpose, _| {
                    assert_eq!(purpose, "file.adm_program_metadata");
                    Some(input.clone())
                })),
                ..Default::default()
            };
            let mut app = SoundApp::new(Engine::new(authored.clone()), None, services);
            let saved_scene = app.engine.session().to_json().unwrap();
            crate::menus::invoke_menu(&mut app, "file.export_adm_bundle", "File > Export > ADM Master and Re-renders…");
            let mut h = Harness::builder()
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx);
                    crate::fonts::install(ctx, true);
                })
                .with_size(egui::vec2(1050.0, 750.0))
                .build_ui_state(|ui, app| crate::dialogs::show(app, ui.ctx()), app);
            h.run_steps(3);
            h.get_by_role_and_label(egui::Role::RadioButton, label).click_accesskit();
            h.run_steps(2);
            if name == "Previous" {
                h.get_by_role_and_label(egui::Role::Button, "Choose previous master…").click_accesskit();
                h.run_steps(2);
            }
            h.get_by_role_and_label(egui::Role::Button, "Browse…").click_accesskit();
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::Button, "OK").click_accesskit();
            h.run_steps(3);
            let wave = std::fs::read(&target).unwrap_or_else(|error| panic!("{error}: {}", h.state().ui.status));
            let decoded: Value = serde_json::from_slice(chunk(&wave, b"scpm")).unwrap();
            assert_eq!(decoded, json!({"schema":"org.soundcraft.adm.program","version":1,"renderer":expected}));
            assert!(h.state().engine.session().to_json().unwrap() == saved_scene, "export changed the session");
            let inspected = h.state_mut().run("file.preview_adm", json!({"path":target})).unwrap();
            assert_eq!(inspected["program_metadata"], decoded);
            assert_eq!(inspected["tracks"][0]["name"], "Authored bed");
            assert_eq!(inspected["tracks"][1]["name"], "Authored object");
            assert_eq!(inspected["tracks"][1]["headphone"], json!({"bypass":true,"direct_to_reverberant_db":-12.0}));
            assert_eq!(inspected["frames"], 1024);
            assert_eq!(inspected["beds"], 1);
            assert_eq!(inspected["objects"], 1);
            for tag in [b"data", b"axml", b"chna"] {
                assert_eq!(chunk(&wave, tag), chunk(&baseline, tag), "{tag:?} changed for {name}");
            }
            if name == "Current"
                && let Some(evidence) = std::env::var_os("SOUNDCRAFT_ADM_PROGRAM_EVIDENCE")
            {
                std::fs::write(evidence, wave).unwrap();
            }
        }
        assert_eq!(std::fs::read(&previous).unwrap(), previous_bytes);
        let mut authored = Engine::new(authored);
        let attempt = |engine: &mut Engine, destination: &Path, donor: &Path| {
            engine.execute("file.export_adm", &json!({"path":destination, "program_metadata":{"source":"previous_master","path":donor}}))
        };
        assert!(attempt(&mut authored, &previous, &previous).unwrap_err().to_string().contains("cannot also be an output file"));

        let collision = dir.join("Collision Stereo.wav");
        let collision_master = dir.join("Collision.wav");
        std::fs::write(&collision, &previous_bytes).unwrap();
        let collision_error = authored
            .execute("file.export_adm_bundle", &json!({"path":collision_master,"program_metadata":{"source":"previous_master","path":collision}}))
            .unwrap_err();
        assert!(collision_error.to_string().contains("cannot also be an output file"));
        assert!(!collision_master.exists());
        assert_eq!(std::fs::read(collision).unwrap(), previous_bytes);

        // An incompatible optional program record doesn't prevent inspection of the donor's
        // standard ADM scene, but choosing it as a source fails without publishing a master.
        let mut damaged = previous_bytes;
        let body = chunk(&damaged, b"scpm");
        let start = body.as_ptr() as usize - damaged.as_ptr() as usize;
        damaged[start] = b'!';
        let bad = dir.join("Incompatible.wav");
        std::fs::write(&bad, damaged).unwrap();
        let inspection = authored.execute("file.preview_adm", &json!({"path":bad})).unwrap();
        assert_eq!(inspection["tracks"][0]["name"], "Donor bed");
        assert!(inspection["program_metadata_error"].is_string());
        let refused = dir.join("Refused.wav");
        assert!(attempt(&mut authored, &refused, &bad).is_err());
        assert!(!refused.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
