use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_engine::transcript::{self, speech::SpeechClip};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Default)]
pub(super) struct LocalSpeech {
    job: Option<Job>,
    status: String,
}

struct Job {
    clip: SpeechClip,
    document: u64,
    reply: mpsc::Receiver<Result<(usize, String), String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl LocalSpeech {
    pub(super) fn cancel(&mut self) {
        if self.job.take().is_some() {
            self.status = text("Transcription canceled.").into();
        }
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui, app: &mut SoundApp) {
        if cfg!(target_arch = "wasm32") {
            return;
        }
        if self.job.as_ref().is_some_and(|job| job.document != app.doc_epoch) {
            self.cancel();
        }
        let selected = transcript::import_target(app.engine.session());
        let recognizer = app.services.recognize_speech.as_ref();
        let mut cancel = false;
        let mut press = false;
        ui.horizontal_wrapped(|ui| {
            press = ui
                .add_enabled(self.job.is_none() && selected.is_some() && recognizer.is_some(), egui::Button::new(text("Transcribe selected clip")))
                .clicked();
            if self.job.is_some() {
                cancel = ui.button(text("Cancel transcription")).clicked();
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        });
        if cancel {
            self.cancel();
        } else if let Some(job) = self.job.take() {
            match job.reply.try_recv() {
                Err(mpsc::TryRecvError::Empty) => self.job = Some(job),
                Err(mpsc::TryRecvError::Disconnected) => self.status = text("The local recognizer stopped without returning a result.").into(),
                Ok(_) if !job.clip.still_current(app.engine.session()) => {
                    self.status = text("The clip or transcript changed. Transcribe the current clip again.").into();
                }
                Ok(Ok((count, tsv))) => {
                    self.status = match app.run("transcript.attach", json!({"clip":job.clip.clip,"tsv":tsv})) {
                        Ok(_) => crate::localized_format!("Transcribed words: {count}", count = count),
                        Err(error) => crate::localization::error_text(&error),
                    };
                }
                Ok(Err(error)) => self.status = crate::localization::error_text(&error),
            }
        }
        if press && let (Some(clip), Some(recognizer)) = (selected, app.services.recognize_speech.as_ref()) {
            match SpeechClip::prepare(app.engine.session(), clip) {
                Ok(clip) => {
                    let (tx, reply) = mpsc::sync_channel(1);
                    let cancel = Arc::new(AtomicBool::new(false));
                    let worker_cancel = Arc::clone(&cancel);
                    let work = clip.clone();
                    let recognize = Arc::clone(recognizer);
                    let ctx = ui.ctx().clone();
                    match std::thread::Builder::new().name("soundcraft-local-speech".into()).spawn(move || {
                        let pcm = work.pcm16k();
                        let result = recognize(&pcm, &worker_cancel).and_then(|words| work.timed_text(&words));
                        let _ = tx.send(result);
                        ctx.request_repaint();
                    }) {
                        Ok(_) => {
                            self.job = Some(Job { clip, document: app.doc_epoch, reply, cancel });
                            self.status = text("Transcribing locally…").into();
                        }
                        Err(error) => self.status = crate::localization::error_text(&error.to_string()),
                    }
                }
                Err(error) => self.status = crate::localization::error_text(&error),
            }
        }
        if !self.status.is_empty() {
            ui.label(&self.status).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &self.status));
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::SampleRate;

    #[test]
    #[ignore = "Requires the optional PocketSphinx interpreter and the generated speech fixture"]
    fn selected_clip_transcribes_original_speech_with_local_model_without_editing_audio() {
        use soundcraft_engine::{Engine, transcript::speech::recognize_local};
        let fixture = std::env::var_os("SOUNDCRAFT_TEST_SPEECH_WAV").expect("set SOUNDCRAFT_TEST_SPEECH_WAV");
        let (_, original) = craft_audio::decode(&std::fs::read(fixture).unwrap(), Some("wav")).unwrap();
        assert_eq!((original.sample_rate, original.num_channels()), (16_000, 1));
        let mut s = Session::new("Original speech", SampleRate::new(16_000).unwrap());
        let voice = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Narration"));
        let other = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unrelated"));
        let timeline = 3_200;
        let offset = 1_600;
        let frames = original.frames() as i64;
        let mut samples = vec![0.0; offset as usize];
        samples.extend_from_slice(&original.channels[0]);
        samples.extend(std::iter::repeat_n(0.0, 1600));
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original",
            craft_audio::AudioBuffer { sample_rate: 16_000, channels: vec![samples] },
            None,
            FileFormat::Wav,
        );
        let other_source = soundcraft_engine::io::add_source(
            &mut s,
            "Other audio",
            craft_audio::AudioBuffer { sample_rate: 16_000, channels: vec![vec![0.1; 400]] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        let unrelated_id = s.new_clip_id();
        soundcraft_engine::edit::place_clip(&mut s, voice, Clip::audio(id, "Selected sentence", source, offset, timeline, frames));
        soundcraft_engine::edit::place_clip(&mut s, other, Clip::audio(unrelated_id, "Unrelated audio", other_source, 0, 0, 400));
        s.edit.selected_clips = vec![id];

        let services = crate::Services { recognize_speech: Some(Arc::new(recognize_local)), ..Default::default() };
        let mut app = SoundApp::new(Engine::new(s), None, services);
        app.transcript_window.open = true;
        let before = app.engine.session().to_json().unwrap();
        let src = Arc::clone(app.engine.session().pool.get(source).unwrap());
        let other_src = Arc::clone(app.engine.session().pool.get(other_source).unwrap());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(1050.0, 730.0))
            .build_ui_state(|ui, app| super::super::show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Button, "Transcribe selected clip").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        for _ in 0..600 {
            h.run_steps(1);
            if h.query_by_label("Transcribed words: 9").is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        h.get_by_role_and_label(egui::Role::Status, "Transcribed words: 9");
        let session = h.state().engine.session();
        let expected = [
            ("the", 150),
            ("quick", 270),
            ("brown", 560),
            ("fox", 910),
            ("jumps", 1280),
            ("over", 1730),
            ("the", 1960),
            ("lazy", 2080),
            ("dog", 2510),
        ];
        for (index, (word, elapsed_ms)) in expected.iter().enumerate() {
            let matches = transcript::search(session, word);
            let hit = matches.iter().find(|hit| hit.word == index && hit.text == *word).unwrap();
            assert_eq!(hit.clip, id);
            assert_eq!(hit.track, voice);
            assert!((hit.at - timeline - elapsed_ms * 16).abs() <= 800, "bad clip-relative timing for {word}: {}", hit.at);
        }
        assert!(Arc::ptr_eq(&src, session.pool.get(source).unwrap()));
        assert!(Arc::ptr_eq(&other_src, session.pool.get(other_source).unwrap()));
        let mut with_text_removed = session.clone();
        with_text_removed.edit.flags.retain(|flag| !flag.starts_with("transcript.source."));
        assert!(before == with_text_removed.to_json().unwrap(), "recognition changed the audio edit");
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert!(h.state().engine.session().to_json().unwrap() == before);
    }
}
