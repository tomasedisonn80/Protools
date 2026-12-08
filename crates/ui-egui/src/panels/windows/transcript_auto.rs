use crate::{
    SoundApp,
    localization::{error_text, text},
};
use serde_json::json;
use soundcraft_engine::transcript::{auto_eligible, auto_track, speech::SpeechClip};
use soundcraft_model::{Clip, ClipId, SourceId, TrackId};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct ClipRevision {
    track: TrackId,
    clip: ClipId,
    source: SourceId,
    offset: i64,
    length: i64,
    stretch: u64,
}

impl ClipRevision {
    fn read(track: TrackId, clip: &Clip) -> Option<Self> {
        Some(Self {
            track,
            clip: clip.id,
            source: clip.source()?,
            offset: clip.source_offset(),
            length: clip.length,
            stretch: clip.stretch.to_bits(),
        })
    }
}

struct Work {
    key: ClipRevision,
    clip: SpeechClip,
    stop: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<Option<String>, String>>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct AutoTranscript {
    document: u64,
    examined: Option<u64>,
    pruned: Option<u64>,
    tried: HashSet<ClipRevision>,
    job: Option<Work>,
    pub(super) status: String,
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    if cfg!(target_arch = "wasm32") || app.services.recognize_speech.is_none() {
        return;
    }
    let mut state = std::mem::take(&mut app.auto_transcript);
    state.tick(app, ctx);
    app.auto_transcript = state;
}

impl AutoTranscript {
    fn tick(&mut self, app: &mut SoundApp, ctx: &egui::Context) {
        if self.document != app.doc_epoch {
            *self = Self { document: app.doc_epoch, ..Default::default() };
        }
        let now = app.engine.revision;
        let session = app.engine.session();
        if self.pruned != Some(now) {
            self.tried = session
                .tracks
                .iter()
                .filter(|track| auto_track(session, track.id))
                .flat_map(|track| track.clips().iter().filter_map(|clip| ClipRevision::read(track.id, clip)))
                .filter(|key| self.tried.contains(key))
                .collect();
            self.pruned = Some(now);
        }
        if let Some(job) = self.job.take() {
            let still_enabled = auto_track(session, job.key.track);
            let active = session.track(job.key.track).and_then(|track| track.clips().iter().find(|clip| clip.id == job.key.clip));
            if still_enabled && active.is_some_and(|clip| auto_eligible(session, job.key.track, clip)) && job.clip.still_current(session) {
                match job.result.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => {
                        self.job = Some(job);
                        return;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.status = text("The local recognizer stopped without returning a result.").into();
                    }
                    Ok(Err(error)) => self.status = error_text(&error),
                    Ok(Ok(None)) => self.status.clear(),
                    Ok(Ok(Some(tsv))) => {
                        self.status = match app.run("transcript.attach_automatic", json!({"track":job.key.track,"clip":job.key.clip,"tsv":tsv})) {
                            Ok(_) => String::new(),
                            Err(error) => error_text(&error),
                        };
                    }
                }
            } else {
                self.status.clear();
            }
            self.examined = None;
        }
        if self.examined == Some(app.engine.revision) {
            return;
        }
        let session = app.engine.session();
        let next = session.tracks.iter().filter(|track| auto_track(session, track.id)).find_map(|track| {
            track.clips().iter().find_map(|clip| {
                let key = ClipRevision::read(track.id, clip)?;
                (!self.tried.contains(&key) && auto_eligible(session, track.id, clip)).then_some(key)
            })
        });
        let Some(key) = next else {
            self.examined = Some(app.engine.revision);
            return;
        };
        self.tried.insert(key);
        let clip = match SpeechClip::prepare(session, key.clip) {
            Ok(clip) => clip,
            Err(error) => {
                self.status = error_text(&error);
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
        };
        let Some(recognize) = app.services.recognize_speech.clone() else { return };
        let ctx = ctx.clone();
        let (sender, result) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let work = clip.clone();
        let repaint = ctx.clone();
        match std::thread::Builder::new().name("soundcraft-automatic-transcription".into()).spawn(move || {
            let response =
                recognize(&work.pcm16k(), &cancel).and_then(|words| work.timed_channel_text(&words)).map(|(count, tsv)| (count > 0).then_some(tsv));
            let _ = sender.send(response);
            repaint.request_repaint();
        }) {
            Ok(_) => {
                self.job = Some(Work { key, clip, stop, result });
                self.status = text("Automatically transcribing track audio…").into();
            }
            Err(error) => {
                self.status = error_text(&error.to_string());
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::{
        Engine,
        transcript::{search, speech::recognize_local},
    };
    use soundcraft_model::{ChannelFormat, Session, TrackKind};
    use soundcraft_time::SampleRate;
    use std::time::Instant;

    fn fixture() -> (Session, TrackId, TrackId) {
        let mut session = Session::new("Opt-in speech", SampleRate::new(16_000).unwrap());
        let dialogue = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let guide = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Guide"));
        session.edit.selected_tracks = vec![dialogue];
        (session, dialogue, guide)
    }

    #[test]
    #[ignore = "Requires the optional PocketSphinx interpreter and two generated speech fixtures"]
    fn opted_in_track_transcribes_new_audio_while_disabled_track_stays_untouched() {
        let (session, dialogue, guide) = fixture();
        let first = std::env::var("SOUNDCRAFT_TEST_SPEECH_WAV").unwrap();
        let second = std::env::var("SOUNDCRAFT_TEST_SECOND_SPEECH_WAV").unwrap();
        let recognitions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = Arc::clone(&recognitions);
        let services = Services {
            recognize_speech: Some(Arc::new(move |pcm, stop| {
                observed.fetch_add(1, Ordering::Relaxed);
                recognize_local(pcm, stop)
            })),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::new(session), None, services);
        app.transcript_window.open = true;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1100.0, 810.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                step(app, ui.ctx());
                crate::panels::windows::show(app, ui.ctx());
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Keep Dialogue transcribed").click_accesskit();
        h.run_steps(3);
        assert!(auto_track(h.state().engine.session(), dialogue));
        assert!(!auto_track(h.state().engine.session(), guide));

        for (track, path) in [(dialogue, &first), (guide, &second)] {
            h.state_mut().engine.execute("file.import_audio", &json!({"path":path,"track":track})).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let hits = loop {
            h.step();
            let hits = search(h.state().engine.session(), "quick");
            if !hits.is_empty() {
                break hits;
            }
            assert!(Instant::now() < deadline, "automatic transcription did not finish: {}", h.state().auto_transcript.status);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track, dialogue);
        assert!((hits[0].at - 270 * 16).abs() <= 800);
        assert!(search(h.state().engine.session(), "door").is_empty());
        assert_eq!(recognitions.load(Ordering::Relaxed), 1);
        h.get_by_label("Keep Dialogue transcribed").click_accesskit();
        h.run_steps(3);
        assert!(!auto_track(h.state().engine.session(), dialogue));

        h.state_mut().engine.execute("file.import_audio", &json!({"path":second,"track":dialogue,"at":100_000})).unwrap();
        h.run_steps(8);
        let session = h.state().engine.session();
        assert_eq!(session.track(dialogue).unwrap().clips().len(), 2);
        assert_eq!(session.track(guide).unwrap().clips().len(), 1);
        assert_eq!(search(session, "quick"), hits);
        assert!(search(session, "door").is_empty());
        assert_eq!(recognitions.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn disabling_track_discards_in_flight_transcript_even_if_recognizer_returns_words() {
        let (mut session, dialogue, _) = fixture();
        let source = soundcraft_engine::io::add_source(
            &mut session,
            "Generated audio",
            craft_audio::AudioBuffer { sample_rate: 16_000, channels: vec![vec![0.3; 8000]] },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let clip = session.new_clip_id();
        soundcraft_engine::edit::place_clip(&mut session, dialogue, Clip::audio(clip, "Generated audio", source, 0, 0, 8000));
        let (started, running) = mpsc::channel();
        let (stopped, canceled) = mpsc::channel();
        let services = Services {
            recognize_speech: Some(Arc::new(move |_, stop| {
                started.send(()).unwrap();
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                stopped.send(()).unwrap();
                Ok(vec![soundcraft_engine::transcript::speech::ModelWord { text: "late".into(), start_ms: 50, end_ms: 100 }])
            })),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::new(session), None, services);
        let ctx = egui::Context::default();
        app.run("transcript.auto_track", json!({"track":dialogue,"enabled":true})).unwrap();
        step(&mut app, &ctx);
        running.recv_timeout(Duration::from_secs(3)).unwrap();
        app.run("transcript.auto_track", json!({"track":dialogue,"enabled":false})).unwrap();
        step(&mut app, &ctx);
        canceled.recv_timeout(Duration::from_secs(3)).unwrap();
        step(&mut app, &ctx);
        assert!(search(app.engine.session(), "late").is_empty());
    }
}
