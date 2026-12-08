use crate::{SoundApp, localization::text};
use egui::{Context, Sense};
use serde_json::{Value, json};
use soundcraft_engine::stem_tools::{self, Input, Results};
use soundcraft_model::{Session, Track, TrackId, TrackKind};
use soundcraft_playback::Player;
use soundcraft_time::Samples;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};
use std::time::Duration;

struct Job {
    canceled: Arc<AtomicBool>,
    reply: Receiver<soundcraft_engine::Result<Option<Results>>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub(crate) struct DragStems {
    generation: u64,
    stems: Vec<usize>,
}

pub(crate) struct State {
    pub(crate) open: bool,
    job: Option<Job>,
    generation: Option<u64>,
    mask: u8,
    cue: usize,
    owner: Option<u64>,
}

impl Default for State {
    fn default() -> Self {
        Self { open: false, job: None, generation: None, mask: 0b111, cue: 0, owner: None }
    }
}

impl State {
    fn stop(&mut self, player: Option<&Player>) {
        if let Some(owner) = self.owner.take()
            && let Some(player) = player
        {
            player.stop_owned_file_preview(owner);
        }
    }

    fn sync(&mut self, generation: Option<u64>, player: Option<&Player>) {
        if self.generation != generation {
            self.stop(player);
            self.generation = generation;
            self.mask = 0b111;
            self.cue = 0;
        }
    }

    fn audition(&mut self, player: Option<&Player>, results: &Results, from: usize) {
        self.stop(player);
        self.cue = from.min(results.frames().saturating_sub(1));
        if let Some(player) = player
            && let Some(audio) = results.audition(self.mask, self.cue)
        {
            let frames = Player::prepare_file_preview(&audio, player.device_rate);
            self.owner = player.play_owned_file_preview(frames, 0);
        }
    }
}

pub(crate) fn cleanup(app: &mut SoundApp) {
    app.stem_window.job = None;
    app.stem_window.stop(app.player.as_ref());
}

fn clear(app: &mut SoundApp) {
    cleanup(app);
    let _ = app.run("stem.clear", json!({}));
}

fn start(app: &mut SoundApp, ctx: &Context, params: &Value) {
    let input: Input = match stem_tools::input(&app.engine, params) {
        Ok(input) => input,
        Err(error) => {
            app.ui.status = crate::localization::error_text(&error.to_string());
            return;
        }
    };
    clear(app);
    let session = app.engine.session_arc();
    let scope = soundcraft_engine::file_access::current();
    let canceled = Arc::new(AtomicBool::new(false));
    let worker_cancel = canceled.clone();
    let (send, reply) = mpsc::channel();
    let ctx = ctx.clone();
    let complete = move || {
        let result = soundcraft_engine::file_access::confine(scope.as_ref(), || {
            stem_tools::analyze(&session, input, || worker_cancel.load(Ordering::Relaxed))
        });
        let _ = send.send(result);
        ctx.request_repaint();
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(error) = std::thread::Builder::new().name("stem-separation".into()).spawn(complete) {
        app.ui.status = error.to_string();
        return;
    }
    #[cfg(target_arch = "wasm32")]
    complete();
    app.stem_window.job = Some(Job { canceled, reply });
}

pub(crate) fn step(app: &mut SoundApp, ctx: &Context) {
    let state = &mut app.stem_window;
    if !state.open {
        state.stop(app.player.as_ref());
    }
    if let Some(job) = &state.job {
        match job.reply.try_recv() {
            Ok(result) => {
                state.job = None;
                match result {
                    Ok(Some(results)) => app.engine.install_stem_results(results),
                    Ok(None) => {}
                    Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                }
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => {
                state.job = None;
                app.ui.status = text("Stem analysis stopped before returning results").into();
            }
        }
    }
    state.sync(app.engine.stem_results().map(|r| r.generation), app.player.as_ref());
}

enum Action {
    Selection,
    File,
    Clear,
    Place(DragStems),
}

pub(crate) fn show(app: &mut SoundApp, ctx: &Context) {
    if !app.stem_window.open {
        return;
    }
    let results = app.engine.stem_results().cloned();
    let player = app.player.as_ref();
    let mut open = true;
    let mut action = None;
    let state = &mut app.stem_window;
    state.sync(results.as_ref().map(|r| r.generation), player);
    egui::Window::new(text("Stem Separator")).id(egui::Id::unique("stem_separator")).open(&mut open).show(ctx, |ui| {
        ui.horizontal(|ui| {
            if ui.button(text("Separate Timeline Selection")).clicked() {
                action = Some(Action::Selection);
            }
            if ui.add_enabled(app.services.pick_open.is_some(), egui::Button::new(text("Separate Audio File"))).clicked() {
                action = Some(Action::File);
            }
        });
        if state.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(text("Separating Audio"));
                if ui.button(text("Cancel")).clicked() {
                    action = Some(Action::Clear);
                }
            });
        }
        let Some(results) = results.as_ref() else { return };
        ui.separator();
        ui.label(&results.source);
        let mut current = state.cue;
        let mut playing = false;
        if let Some(owner) = state.owner
            && let Some(player) = player
        {
            match player.owned_file_preview_cursor(owner) {
                Some((frame, true)) => {
                    current = state.cue.saturating_add((frame as u64 * u64::from(results.sample_rate) / u64::from(player.device_rate)) as usize);
                    playing = true;
                    ctx.request_repaint_after(Duration::from_millis(35));
                }
                _ => state.stop(Some(player)),
            }
        }
        let previous_mask = state.mask;
        ui.horizontal(|ui| {
            for (index, name) in stem_tools::NAMES.iter().enumerate() {
                let bit = 1 << index;
                let mut selected = state.mask & bit != 0;
                if ui.checkbox(&mut selected, text(name)).changed() {
                    state.mask ^= bit;
                }
            }
        });
        current = current.min(results.frames() - 1);
        let mut seconds = current as f64 / f64::from(results.sample_rate);
        let duration = (results.frames() - 1) as f64 / f64::from(results.sample_rate);
        let seek = ui.add(egui::Slider::new(&mut seconds, 0.0..=duration).text(text("Stem Audition Position")).suffix(" s")).changed();
        if seek {
            current = (seconds * f64::from(results.sample_rate)).round() as usize;
            state.cue = current;
        }
        if playing && (seek || state.mask != previous_mask) {
            state.audition(player, results, current);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(player.is_some_and(|p| !p.silent) && state.mask != 0, egui::Button::new(text("Audition Stems"))).clicked() {
                state.audition(player, results, current);
            }
            if ui.add_enabled(state.owner.is_some(), egui::Button::new(text("Stop Stem Audition"))).clicked() {
                state.cue = current;
                state.stop(player);
            }
        });
        let drag = DragStems { generation: results.generation, stems: (0..3).filter(|index| state.mask & (1 << index) != 0).collect() };
        ui.horizontal(|ui| {
            if ui.add_enabled(!drag.stems.is_empty(), egui::Button::new(text("Place Stems on New Tracks"))).clicked() {
                action = Some(Action::Place(drag.clone()));
            }
            if ui.button(text("Clear Stem Results")).clicked() {
                action = Some(Action::Clear);
            }
        });
        if !drag.stems.is_empty() {
            let response = ui.add(egui::Button::new(text("Drag Selected Stems to Timeline")).frame(false).sense(Sense::click_and_drag()));
            response.dnd_set_drag_payload(drag);
            if response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
    });
    app.stem_window.open = open;
    if !open {
        app.stem_window.stop(app.player.as_ref());
    }
    match action {
        Some(Action::Selection) => start(app, ctx, &json!({})),
        Some(Action::File) => {
            if let Some(path) = app.services.pick_open.as_ref().and_then(|pick| pick("stem.separate", craft_audio::DECODE_EXTENSIONS)) {
                if let Some(path) = path.to_str() {
                    start(app, ctx, &json!({"path":path}));
                } else {
                    app.ui.status = text("The selected file path cannot be read").into();
                }
            }
        }
        Some(Action::Clear) => clear(app),
        Some(Action::Place(drag)) => {
            let _ = app.run("stem.place", json!({"generation":drag.generation,"stems":drag.stems}));
        }
        None => {}
    }
}

pub(crate) fn drop_targets(s: &Session, drag: &DragStems, start: TrackId, results: Option<&Results>) -> Option<Vec<TrackId>> {
    let results = results.filter(|r| r.generation == drag.generation)?;
    let channels = results.stem(0)?.channels.len();
    let accepts = |track: &Track| {
        track.kind == TrackKind::Audio
            && !track.frozen
            && track.format.channels() == channels
            && track.playlist().is_some()
            && soundcraft_engine::edit::shown(s, track)
    };
    let first = s.tracks.iter().position(|t| t.id == start && accepts(t))?;
    let targets: Vec<_> = s.tracks[first..].iter().filter(|t| accepts(t)).map(|t| t.id).take(drag.stems.len()).collect();
    (targets.len() == drag.stems.len() && !targets.is_empty()).then_some(targets)
}

pub(crate) fn drop_stems(app: &mut SoundApp, drag: &DragStems, track: TrackId, at: Samples) {
    if let Some(tracks) = drop_targets(app.engine.session(), drag, track, app.engine.stem_results().map(AsRef::as_ref)) {
        let _ = app.run("stem.place", json!({"generation":drag.generation,"stems":drag.stems,"tracks":tracks,"at":at}));
    } else {
        app.ui.status = text("Drop on compatible audio tracks with room for the selected stems").into();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::{Engine, io};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat};
    use soundcraft_time::Range;

    #[test]
    fn stem_window_auditions_individual_stems_and_a_synchronized_subset_through_a_seek() {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Original mix"));
        let signal: Vec<_> = (0..12_000)
            .map(|frame| (std::f32::consts::TAU * frame as f32 / 64.0).sin() * 0.2 + if frame % 1709 == 1337 { 0.5 } else { 0.0 })
            .collect();
        let source = io::add_source(
            &mut s,
            "Original mix",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone(), signal.iter().map(|sample| sample * 0.7).collect()] },
            None,
            FileFormat::Wav,
        );
        let start = 3_200;
        let end = start + 12_000;
        let clip = Clip::audio(s.new_clip_id(), "Original mix", source, 0, start, end - start);
        let clip_id = clip.id;
        soundcraft_engine::edit::place_clip(&mut s, track, clip);
        s.edit.selected_tracks = vec![track];
        s.edit.selection = Range::new(start, end);
        let engine = Engine::new(s);
        let (player, mut callback) = Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.run("window.stem_separator", json!({"value":true})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            |ui, app| {
                let ctx = ui.ctx().clone();
                step(app, &ctx);
                show(app, &ctx);
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Separate Timeline Selection").click();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while h.state().engine.stem_results().is_none() {
            assert!(std::time::Instant::now() < deadline, "{}", h.state().ui.status);
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(2));
        }
        let results = h.state().engine.stem_results().unwrap().clone();
        assert_eq!(results.origin, Some(start));

        let mut check = |offset: usize, mask: u8| {
            let mut actual = [0.0; 512];
            callback(&mut actual);
            let mut independent = results.stem(0).unwrap().clone();
            for (channel, wave) in independent.channels.iter_mut().enumerate() {
                *wave = (offset..results.frames())
                    .map(|frame| {
                        (0..3).filter(|&which| mask & (1 << which) != 0).map(|which| results.stem(which).unwrap().channels[channel][frame]).sum()
                    })
                    .collect();
            }
            let expected = Player::prepare_file_preview(&independent, 48_000);
            for (frame, pair) in actual.chunks_exact(2).enumerate() {
                for (channel, sample) in pair.iter().enumerate() {
                    assert!(
                        (sample - expected[frame][channel]).abs() < 1e-6,
                        "channel {channel}, frame {frame}, mask {mask}, got {sample}, expected {}",
                        expected[frame][channel]
                    );
                }
            }
        };

        for name in ["Transient", "Residual"] {
            h.get_by_label(name).click();
            h.run_steps(2);
        }
        h.get_by_label("Audition Stems").click();
        h.run_steps(2);
        check(0, 0b001);
        h.get_by_label("Stop Stem Audition").click();
        h.run_steps(2);
        assert!(!h.state().player.as_ref().unwrap().file_preview_active());

        h.get_by_label("Tonal").click();
        h.run_steps(2);
        h.get_by_label("Transient").click();
        h.run_steps(2);
        h.get_by_label("Audition Stems").click();
        h.run_steps(2);
        check(h.state().stem_window.cue, 0b010);
        h.get_by_label("Tonal").click();
        h.run_steps(2);
        let together = h.state().stem_window.cue;
        assert!(together > 256);
        check(together, 0b011);

        h.get_by_role_and_label(egui::accesskit::Role::Slider, "Stem Audition Position").set_value_accesskit(0.137);
        h.run_steps(2);
        let seek = h.state().stem_window.cue;
        assert!(seek > together + 256 && seek < results.frames() - 256, "seek gave frame {seek} from {together}");
        check(seek, 0b011);

        h.get_by_label("Stop Stem Audition").click();
        h.run_steps(2);
        let app = h.state();
        assert!(!app.player.as_ref().unwrap().file_preview_active());
        assert_eq!(app.engine.session().tracks.len(), 1);
        assert_eq!(app.engine.session().find_clip(clip_id).unwrap().1.range(), Range::new(start, end));
        assert_eq!(app.engine.session().edit.selection, Range::new(start, end));
        assert!(!app.engine.can_undo());
        h.get_by_label("Clear Stem Results").click();
        h.run_steps(2);
        assert!(h.state().engine.stem_results().is_none());
        assert!(h.query_by_label("Tonal").is_none());
    }
}
