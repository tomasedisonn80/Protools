use super::{Host, library::checked_folder};
use crate::localization::{error_text, text};
use std::path::Path;

const MAX_TRANSFER_ROOTS: usize = 128;

pub(super) fn menu(ui: &mut egui::Ui, host: &mut Host<'_>, location: &Path) {
    ui.menu_button(text("Media Storage"), |ui| {
        let add = ui.add_enabled(host.transfer_only_roots.len() < MAX_TRANSFER_ROOTS, egui::Button::new(text("Mark Current Folder Transfer Only")));
        if add.clicked() {
            match checked_folder(location) {
                Ok(path) => {
                    host.transfer_only_roots.insert(path);
                    *host.status = text("Folder marked transfer only.").into();
                    ui.close();
                }
                Err(error) => *host.status = error_text(&error),
            }
        }
        let mut removed = None;
        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
            for path in host.transfer_only_roots.iter() {
                let path = path.to_string_lossy();
                ui.label(path.as_ref());
                let label = crate::localized_format!("Allow playback links in {path}", path = path);
                if ui.button(label).clicked() {
                    removed = Some(path.into_owned());
                }
            }
        });
        if let Some(path) = removed {
            host.transfer_only_roots.remove(Path::new(&path));
        }
    });
}

#[cfg(test)]
mod tests {
    use crate::{Services, SoundApp, UiState};
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_engine::{
        Engine,
        file_access::{AutomationRoots, confine},
    };
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn workspace(engine: Engine, state: UiState) -> Harness<'static, SoundApp> {
        let mut app = SoundApp::new(engine, None, Services::default());
        app.ui = state;
        app.run("window.workspace", json!({})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        h
    }

    fn write_audio(path: &Path, sample: f32) -> Vec<u8> {
        let pcm = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![sample; 96]] };
        let encoded = craft_audio::encode(&pcm, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(path, &encoded).unwrap();
        encoded
    }

    #[test]
    fn workspace_imports_from_a_transfer_only_folder_and_reopens_with_the_folder_unavailable() {
        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Transfer-Only").unwrap().canonicalize().unwrap();
        let transfer = fixture.join("Transfer");
        let playback = fixture.join("Playback");
        std::fs::create_dir(&transfer).unwrap();
        std::fs::create_dir(&playback).unwrap();
        let managed = transfer.join("Room.wav");
        let original = transfer.join("Slate.wav");
        write_audio(&managed, 0.125);
        let native_pcm = write_audio(&original, -0.375);
        let project = playback.join("Edit.scraft");
        let scope = AutomationRoots::new(&[&transfer, &playback], &[&playback]).unwrap().unwrap();
        let mut engine = confine(Some(&scope), || {
            let settings = UiState { workspace_dir: transfer.to_str().unwrap().to_owned(), ..UiState::default() };
            let mut h = workspace(Engine::default(), settings);
            h.get_by_label("Media Storage").click_accesskit();
            h.run_steps(3);
            h.get_by_label("Mark Current Folder Transfer Only").click_accesskit();
            h.run_steps(3);
            let restored: UiState = serde_json::from_slice(&serde_json::to_vec(&h.state().ui).unwrap()).unwrap();
            assert_eq!(restored.workspace_transfer_only_roots, [transfer.clone()].into());
            drop(h);

            let mut engine = Engine::default();
            engine.execute("session.save", &json!({"path": project})).unwrap();
            let mut h = workspace(engine, restored);
            let deadline = Instant::now() + Duration::from_secs(10);
            while h.query_by_label("🔊 Room.wav").is_none() {
                h.step();
                assert!(Instant::now() < deadline, "Workspace did not list the selected folder");
                std::thread::sleep(Duration::from_millis(2));
            }
            h.get_by_label("🔊 Room.wav").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            while h.state().engine.session().sources.is_empty() {
                h.step();
                assert!(Instant::now() < deadline, "Workspace did not import the transfer audio");
                std::thread::sleep(Duration::from_millis(2));
            }
            let engine = &mut h.state_mut().engine;
            engine.execute("file.import_audio", &json!({"path": original, "transfer_only": true, "preserve_native": true})).unwrap();
            assert_eq!(engine.session().sources.len(), 2);
            for source in &engine.session().sources {
                assert!(Path::new(&source.path).starts_with("Audio Files"), "{}", source.path);
            }
            let native_file = playback.join(&engine.session().sources[1].path);
            assert_eq!(std::fs::read(native_file).unwrap(), native_pcm);
            std::mem::take(engine)
        });

        std::fs::rename(&transfer, fixture.join("Disconnected Transfer")).unwrap();
        let scope = AutomationRoots::new(&[&playback], &[&playback]).unwrap().unwrap();
        confine(Some(&scope), || {
            engine.execute("session.save", &json!({"path": project})).unwrap();
            let mut reopened = Engine::default();
            reopened.execute("session.open", &json!({"path": project})).unwrap();
            assert_eq!(reopened.session().sources.len(), 2);
            for (source, sample) in reopened.session().sources.iter().zip([0.125_f32, -0.375]) {
                assert!(Path::new(&source.path).starts_with("Audio Files"));
                let path = playback.join(&source.path);
                assert!(path.is_file());
                let decoded = reopened.session().pool.get(source.id).unwrap();
                assert!(decoded.buffer.channels[0].iter().all(|value| (*value - sample).abs() < 0.0001));
            }
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
