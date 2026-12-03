use crate::SoundApp;
use crate::localization::text;
use egui::{Context, Ui};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_engine::cmd::{ClipTempoEstimate, ClipTempoInput, clip_ids_param, declared_clip_tempo, elastic_ratio, valid_declared_tempo};
use soundcraft_model::ClipId;
use std::sync::{Arc, OnceLock};

use super::{DialogCommand, buttons_enabled};

#[derive(Debug, Clone)]
enum Analysis {
    Ready,
    Running(Arc<OnceLock<ClipTempoEstimate>>),
    Unavailable,
}

#[derive(Debug, Clone)]
pub struct ElasticProperties {
    clips: Vec<ClipId>,
    first: ClipId,
    name: String,
    initial_ratio: f64,
    ratio: f64,
    initial_source_bpm: Option<f64>,
    source_bpm: String,
    analysis: Analysis,
}

impl ElasticProperties {
    pub(super) fn new(e: &Engine) -> Option<Self> {
        let s = e.session();
        let clips: Vec<_> =
            clip_ids_param(e, &serde_json::Value::Null).into_iter().filter(|id| s.find_clip(*id).is_some_and(|(_, clip)| clip.is_audio())).collect();
        let first = *clips.first()?;
        let (_, clip) = s.find_clip(first)?;
        let ratio = elastic_ratio(s, first)?;
        let initial_source_bpm = declared_clip_tempo(s, first);
        let source_bpm = initial_source_bpm.map(|bpm| bpm.to_string()).unwrap_or_default();
        Some(Self { clips, first, name: clip.name.clone(), initial_ratio: ratio, ratio, initial_source_bpm, source_bpm, analysis: Analysis::Ready })
    }

    pub(super) fn show(&mut self, app: &SoundApp, ui: &mut Ui, enter: bool) -> Option<DialogCommand> {
        ui.heading(&self.name);
        if ui.add_enabled(matches!(self.analysis, Analysis::Ready | Analysis::Unavailable), egui::Button::new(text("Analyze Source Tempo"))).clicked()
        {
            self.analysis = ClipTempoInput::from_clip(app.engine.session(), self.first)
                .and_then(|input| start_analysis(input, ui.ctx()))
                .unwrap_or(Analysis::Unavailable);
        }
        match &self.analysis {
            Analysis::Ready => {}
            Analysis::Unavailable => {
                ui.label(text("Source tempo analysis is unavailable."));
            }
            Analysis::Running(job) => match job.get() {
                Some(estimate) => {
                    let label = estimate.bpm.map_or_else(
                        || text("Not enough regular transients to estimate a source tempo.").to_owned(),
                        |bpm| crate::localized_format!("Estimated source tempo: {bpm:.1} BPM", bpm = bpm),
                    );
                    ui.label(label);
                }
                None => {
                    ui.label(text("Analyzing source tempo…"));
                }
            },
        }

        if let Some(action) = self.source_tempo_controls(ui) {
            return Some(action);
        }

        let label = text("Stretch ratio");
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(egui::DragValue::new(&mut self.ratio).range(0.05..=20.0).speed(0.01).fixed_decimals(2)).accessible_name(label);
        });
        let changed = self.ratio != self.initial_ratio || self.clips.len() > 1;
        buttons_enabled(ui, "Apply Stretch", enter, changed)
            .then(|| ("clip.elastic_properties".into(), json!({"clips": self.clips, "ratio": self.ratio})))
    }

    fn source_tempo_controls(&mut self, ui: &mut Ui) -> Option<DialogCommand> {
        ui.separator();
        let label = text("Declared source tempo (BPM)");
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(&mut self.source_bpm).desired_width(95.0))
                .accessible_name(label)
                .on_hover_text(text("Leave blank to clear the declared tempo."));
        });
        let value = self.source_bpm.trim();
        let bpm = value.parse::<f64>().ok().filter(|bpm| valid_declared_tempo(*bpm));
        let valid = value.is_empty() || bpm.is_some();
        ui.horizontal(|ui| {
            let save = ui.add_enabled(valid && bpm != self.initial_source_bpm, egui::Button::new(text("Save Source Tempo"))).clicked();
            let conform = ui.add_enabled(bpm.is_some(), egui::Button::new(text("Match Clip to Session Tempo"))).clicked();
            if save {
                return Some(("clip.set_source_tempo".into(), json!({"clip": self.first, "bpm": bpm})));
            }
            if conform && let Some(bpm) = bpm {
                return Some(("clip.conform_to_tempo".into(), json!({"clip": self.first, "source_bpm": bpm})));
            }
            None
        })
        .inner
    }
}

fn start_analysis(input: ClipTempoInput, ctx: &Context) -> Option<Analysis> {
    let result = Arc::new(OnceLock::new());
    let completion = Arc::clone(&result);
    let ctx = ctx.clone();
    let work = move || {
        let _ = completion.set(input.estimate());
        ctx.request_repaint();
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new().name("elastic-source-tempo".into()).spawn(work).ok()?;
    #[cfg(target_arch = "wasm32")]
    work();
    Some(Analysis::Running(result))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use craft_audio::AudioBuffer;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    #[test]
    fn elastic_properties_displays_source_tempo_without_warping_the_clip() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz() as usize;
        let period = rate / 2;
        let mut samples = vec![0.0; 8 * period];
        for beat in 0..7 {
            let start = rate / 8 + beat * period;
            for frame in 0..rate / 350 {
                samples[start + frame] = (1.0 - frame as f32 / (rate / 350) as f32) * (frame as f32 * 0.83).sin();
            }
        }
        let length = samples.len() as i64;
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Original clicks"));
        let audio = AudioBuffer { sample_rate: rate as u32, channels: vec![samples] };
        let source = soundcraft_engine::io::add_source(&mut s, "Original clicks", audio, None, FileFormat::Wav);
        let id = s.new_clip_id();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "Original clicks", source, 0, 1200, length));
        s.edit.selected_clips.push(id);
        let app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        let original = app.engine.session().clone();
        let properties = ElasticProperties::new(&app.engine).unwrap();
        let mut h = Harness::builder().build_ui_state(
            |ui, (app, draft)| {
                assert!(draft.show(app, ui, false).is_none());
            },
            (app, properties),
        );
        h.run_steps(2);
        h.get_by_label("Analyze Source Tempo").click();
        h.run_steps(1);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while h.query_by_label("Estimated source tempo: 120.0 BPM").is_none() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            h.run_steps(1);
        }
        assert!(h.query_by_label("Estimated source tempo: 120.0 BPM").is_some());
        assert!(h.state().0.engine.session() == &original, "source analysis should leave the session unchanged");
        assert!(!h.state().0.engine.can_undo());
    }

    #[test]
    fn elastic_properties_saves_a_tempo_separately_from_matching_the_session() {
        use egui::accesskit::Role;
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Loop"));
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Loop",
            AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 96_000]] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "Loop", source, 0, 0, 96_000));
        s.edit.selected_clips.push(id);
        let app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        let properties = ElasticProperties::new(&app.engine).unwrap();
        let mut h = Harness::builder().build_ui_state(
            |ui, (app, draft, action)| {
                if let Some(submit) = draft.show(app, ui, false) {
                    *action = Some(submit);
                }
            },
            (app, properties, None),
        );
        h.run_steps(2);
        h.get_by_role_and_label(Role::TextInput, "Declared source tempo (BPM)").click();
        h.run_steps(1);
        h.event(egui::Event::Text("90".into()));
        h.run_steps(1);
        h.get_by_label("Save Source Tempo").click();
        h.run_steps(2);
        assert_eq!(h.state_mut().2.take(), Some(("clip.set_source_tempo".into(), json!({"clip": id, "bpm": 90.0}))));

        h.get_by_label("Match Clip to Session Tempo").click();
        h.run_steps(2);
        assert_eq!(h.state_mut().2.take(), Some(("clip.conform_to_tempo".into(), json!({"clip": id, "source_bpm": 90.0}))));
    }
}
