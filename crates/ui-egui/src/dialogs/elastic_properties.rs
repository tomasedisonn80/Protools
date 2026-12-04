use crate::SoundApp;
use crate::localization::{error_text, text};
use egui::{Context, Ui};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_engine::cmd::{
    ClipSourceMeter, ClipTempoEstimate, ClipTempoInput, MIN_ELASTIC_INPUT_DB, WarpMap, clip_ids_param, declared_clip_meter, declared_clip_tempo,
    elastic_input_db, elastic_ratio, preview_exterior_warp, valid_declared_tempo, warp_map,
};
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
    initial_input_db: f64,
    input_db: f64,
    initial_source_bpm: Option<f64>,
    source_bpm: String,
    initial_meter: Option<ClipSourceMeter>,
    meter: ClipSourceMeter,
    meter_declared: bool,
    analysis: Analysis,
    warp: Option<WarpControls>,
}

#[derive(Debug, Clone)]
struct WarpControls {
    map: WarpMap,
    anchors: String,
    source: String,
    target: String,
}

impl WarpControls {
    fn new(map: WarpMap, target: i64) -> Self {
        let anchors = map.anchors.iter().map(|anchor| anchor.source.to_string()).collect::<Vec<_>>().join(", ");
        Self { map, anchors, source: String::new(), target: target.to_string() }
    }

    fn show(&mut self, app: &SoundApp, ui: &mut Ui, clip: ClipId, input_db: f64) -> Option<DialogCommand> {
        if let Some(action) = self.anchor_controls(ui, clip) {
            return Some(action);
        }
        if !self.map.anchors.is_empty()
            && let Some(action) = self.exterior_controls(app, ui, clip, input_db)
        {
            return Some(action);
        }
        ui.add_enabled(self.map.timing_edited, egui::Button::new(text("Reset Warp Timing")))
            .clicked()
            .then(|| ("clip.reset_warp".into(), json!({"clip": clip})))
    }

    fn anchor_controls(&mut self, ui: &mut Ui, clip: ClipId) -> Option<DialogCommand> {
        let label = text("Anchor source offsets (samples)");
        ui.label(label);
        ui.add_enabled(!self.map.exterior_rendered, egui::TextEdit::singleline(&mut self.anchors)).accessible_name(label);
        let points = self.anchors.split(',').map(|point| point.trim().parse::<i64>()).collect::<Result<Vec<_>, _>>().ok();
        let edited = points.as_ref().is_some_and(|values| !values.iter().copied().eq(self.map.anchors.iter().map(|pin| pin.source)));
        if ui.add_enabled(edited && !self.map.exterior_rendered, egui::Button::new(text("Save Anchors"))).clicked() {
            return Some(("clip.warp_anchors".into(), json!({"clip": clip, "anchors": points})));
        }
        None
    }

    fn exterior_controls(&mut self, app: &SoundApp, ui: &mut Ui, clip: ClipId, input_db: f64) -> Option<DialogCommand> {
        ui.label(text("Pinned source offset → timeline sample"));
        egui::ScrollArea::vertical().id_salt("warp_anchor_positions").max_height(66.0).show(ui, |ui| {
            for pin in &self.map.anchors {
                ui.label(format!("{} → {}", pin.source, pin.target));
            }
        });
        for (label, value) in [("Transient source offset (samples)", &mut self.source), ("Target timeline sample", &mut self.target)] {
            let label = text(label);
            ui.label(label);
            ui.text_edit_singleline(value).accessible_name(label);
        }
        let positions = self.checked_exterior(app, ui, clip);
        if ui.add_enabled(positions.is_some(), egui::Button::new(text("Move Exterior Transient"))).clicked()
            && let Some((source, target)) = positions
        {
            return Some(("clip.warp_exterior".into(), json!({"clip": clip, "source": source, "target": target, "input_db": input_db})));
        }
        None
    }

    fn checked_exterior(&self, app: &SoundApp, ui: &mut Ui, clip: ClipId) -> Option<(i64, i64)> {
        let (source, target) = self.source.trim().parse::<i64>().ok().zip(self.target.trim().parse::<i64>().ok())?;
        let session = app.engine.session();
        let (track, clip) = session.find_clip(clip)?;
        let preview = match preview_exterior_warp(session, track, clip, source, target) {
            Ok(preview) => preview,
            Err(error) => {
                ui.colored_label(ui.visuals().warn_fg_color, error_text(&error.to_string()));
                return None;
            }
        };
        let mut supported = true;
        for segment in preview.segments.iter().filter(|segment| !segment.supported) {
            let warning = crate::localized_format!(
                "Timeline samples {start}–{end} (source {source_start}–{source_end}) need {ratio:.3}×. {processor} supports {minimum}–{maximum}×. Change the target sample.",
                start = segment.start,
                end = segment.end,
                source_start = segment.source_start,
                source_end = segment.source_end,
                ratio = segment.ratio,
                processor = text(preview.processor),
                minimum = preview.minimum,
                maximum = preview.maximum,
            );
            ui.colored_label(ui.visuals().warn_fg_color, warning);
            supported = false;
        }
        if !preview.fits_timeline {
            ui.colored_label(ui.visuals().warn_fg_color, text("The warped clip must fit on the timeline."));
        }
        (supported && preview.fits_timeline).then_some((source, target))
    }
}

impl ElasticProperties {
    pub(super) fn new(e: &Engine) -> Option<Self> {
        let s = e.session();
        let clips: Vec<_> =
            clip_ids_param(e, &serde_json::Value::Null).into_iter().filter(|id| s.find_clip(*id).is_some_and(|(_, clip)| clip.is_audio())).collect();
        let first = *clips.first()?;
        let (_, clip) = s.find_clip(first)?;
        let ratio = elastic_ratio(s, first)?;
        let input_db = elastic_input_db(s, first);
        let initial_source_bpm = declared_clip_tempo(s, first);
        let source_bpm = initial_source_bpm.map(|bpm| bpm.to_string()).unwrap_or_default();
        let initial_meter = declared_clip_meter(s, first);
        let meter = initial_meter.unwrap_or(ClipSourceMeter { numerator: 4, denominator: 4 });
        let warp = if clips.len() == 1 { warp_map(s, clip).ok().map(|warp| WarpControls::new(warp, s.edit.selection.start)) } else { None };
        Some(Self {
            clips,
            first,
            name: clip.name.clone(),
            initial_ratio: ratio,
            ratio,
            initial_input_db: input_db,
            input_db,
            initial_source_bpm,
            source_bpm,
            initial_meter,
            meter,
            meter_declared: initial_meter.is_some(),
            analysis: Analysis::Ready,
            warp,
        })
    }

    pub(super) fn show(&mut self, app: &SoundApp, ui: &mut Ui, enter: bool) -> Option<DialogCommand> {
        ui.heading(&self.name);
        if let Some(action) = self.source_meter_controls(ui) {
            return Some(action);
        }
        self.analysis_controls(app, ui);

        if let Some(action) = self.source_tempo_controls(ui) {
            return Some(action);
        }

        self.input_control(ui);
        let s = app.engine.session();
        if let Some(warp) = &self.warp
            && let Some((track, _)) = s.find_clip(self.first)
            && let Some(track) = s.track(track)
            && (warp.map.follows_session_tempo || (track.ticks_timebase && track.elastic.is_some()))
        {
            let mut enabled = warp.map.follows_session_tempo;
            if ui.checkbox(&mut enabled, text("Follow Session Tempo")).changed() {
                return Some(("clip.follow_session_tempo".into(), json!({"clip": self.first, "enabled": enabled})));
            }
        }
        if let Some(warp) = &mut self.warp
            && let Some(action) = ui.collapsing(text("Warp Anchors"), |ui| warp.show(app, ui, self.first, self.input_db)).body_returned.flatten()
        {
            return Some(action);
        }

        self.stretch_controls(ui, enter)
    }

    fn input_control(&mut self, ui: &mut Ui) {
        let label = text("Elastic input attenuation (dB)");
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(egui::DragValue::new(&mut self.input_db).range(MIN_ELASTIC_INPUT_DB..=0.0).speed(0.25).max_decimals(2)).accessible_name(label);
        });
        if self.warp.as_ref().is_some_and(|warp| warp.map.exterior_rendered) && self.input_db != self.initial_input_db {
            ui.label(text("Elastic input applies to the next exterior edit."));
        }
    }

    fn stretch_controls(&mut self, ui: &mut Ui, enter: bool) -> Option<DialogCommand> {
        let label = text("Stretch ratio");
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(egui::DragValue::new(&mut self.ratio).range(0.05..=20.0).speed(0.01).fixed_decimals(2)).accessible_name(label);
        });
        let input_changed = self.input_db != self.initial_input_db;
        let ratio_changed =
            self.warp.as_ref().is_none_or(|warp| !warp.map.exterior_rendered) && (self.ratio != self.initial_ratio || self.clips.len() > 1);
        let button = if input_changed && !ratio_changed { "Apply Elastic Input" } else { "Apply Stretch" };
        if buttons_enabled(ui, button, enter, input_changed || ratio_changed) {
            let mut params = json!({"clips": self.clips});
            if ratio_changed {
                params["ratio"] = json!(self.ratio);
            }
            if input_changed {
                params["input_db"] = json!(self.input_db);
            }
            return Some(("clip.elastic_properties".into(), params));
        }
        None
    }

    fn source_meter_controls(&mut self, ui: &mut Ui) -> Option<DialogCommand> {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.meter_declared, text("Declare Source Meter"));
            ui.add_enabled_ui(self.meter_declared, |ui| {
                ui.add(egui::DragValue::new(&mut self.meter.numerator).range(1..=64)).accessible_name(text("Source meter beats"));
                ui.label("/");
                ui.add(egui::DragValue::new(&mut self.meter.denominator).range(1..=64)).accessible_name(text("Source meter beat denominator"));
            });
            let meter = self.meter_declared.then_some(self.meter);
            ui.add_enabled(meter != self.initial_meter, egui::Button::new(text("Save Source Meter")))
                .clicked()
                .then(|| ("clip.set_source_meter".into(), json!({"clip": self.first, "meter": meter})))
        })
        .inner
    }

    fn analysis_controls(&mut self, app: &SoundApp, ui: &mut Ui) {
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
                    if let Some(meter) = estimate.meter {
                        ui.label(crate::localized_format!(
                            "Complete source bars: {count} ({numerator}/{denominator})",
                            count = estimate.bars.len(),
                            numerator = meter.numerator,
                            denominator = meter.denominator
                        ));
                    }
                    if let Some(bpm) = estimate.bpm
                        && ui.button(text("Use Estimated Tempo")).clicked()
                    {
                        self.source_bpm = format!("{bpm:.3}");
                    }
                }
                None => {
                    ui.label(text("Analyzing source tempo…"));
                }
            },
        }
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

    #[test]
    fn elastic_properties_declares_a_seven_pulse_source_bar_and_uses_its_estimate() {
        use egui::accesskit::Role;
        let mut s = Session::default();
        let rate = s.sample_rate.hz() as usize;
        let period = rate / 3;
        let mut samples = vec![0.0; 7 * period];
        for beat in 0..7 {
            samples[beat * period..beat * period + 96].fill(0.5);
        }
        let length = samples.len() as i64;
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Seven pulse loop"));
        let audio = AudioBuffer { sample_rate: rate as u32, channels: vec![samples] };
        let source = soundcraft_engine::io::add_source(&mut s, "Seven pulse loop", audio, None, FileFormat::Wav);
        let id = s.new_clip_id();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "Seven pulse loop", source, 0, 0, length));
        s.edit.selected_clips.push(id);
        let app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        let project_map = app.engine.session().tempo.clone();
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
        h.get_by_label("Declare Source Meter").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::SpinButton, "Source meter beats").set_value_accesskit(7.0);
        h.run_steps(1);
        h.get_by_role_and_label(Role::SpinButton, "Source meter beat denominator").set_value_accesskit(8.0);
        h.run_steps(1);
        h.get_by_label("Save Source Meter").click();
        h.run_steps(2);
        let (app, draft, action) = h.state_mut();
        let (command, params) = action.take().unwrap();
        assert_eq!(command, "clip.set_source_meter");
        assert_eq!(params, json!({"clip": id, "meter": {"numerator": 7, "denominator": 8}}));
        app.engine.execute(&command, &params).unwrap();
        *draft = ElasticProperties::new(&app.engine).unwrap();

        h.run_steps(2);
        h.get_by_label("Analyze Source Tempo").click();
        h.run_steps(1);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while h.query_by_label("Complete source bars: 1 (7/8)").is_none() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            h.run_steps(1);
        }
        assert!(h.query_by_label("Complete source bars: 1 (7/8)").is_some());
        h.get_by_label("Use Estimated Tempo").click();
        h.run_steps(2);
        let bpm = h.get_by_role_and_label(Role::TextInput, "Declared source tempo (BPM)").value().unwrap().parse::<f64>().unwrap();
        assert!((bpm - 90.0).abs() < 0.15);
        assert_eq!(h.state().0.engine.session().tempo, project_map);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod linked_warp_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn exterior_warp_dialog_moves_a_linked_drum_event_and_undo_restores_both_tracks() {
        let mut session = Session::default();
        let buses = ["Close microphone", "Room microphone"].map(|name| session.add_bus(name, ChannelFormat::Mono));
        let starts = [1_024, 1_061];
        let transient = 3_000;
        let clips = [0, 1].map(|index| {
            let name = ["Close drum", "Room drum"][index];
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            session.track_mut(track).unwrap().mixer.output = Route::Bus(buses[index]);
            let mut pcm = vec![0.0; 6_000];
            pcm[transient] = [0.8, 0.5][index];
            let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![pcm] };
            let source = soundcraft_engine::io::add_source(&mut session, name, audio, None, FileFormat::Wav);
            let clip = Clip::audio(session.new_clip_id(), name, source, 0, starts[index], 6_000);
            let id = clip.id;
            soundcraft_engine::edit::place_clip(&mut session, track, clip);
            (track, id)
        });
        session.edit.selected_clips = vec![clips[0].1];
        let mut app = SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.run("track.group", json!({"name": "Phase-aligned drums", "tracks": [clips[0].0, clips[1].0], "edit": true, "mix": false})).unwrap();
        app.run("clip.warp_anchors", json!({"clip": clips[0].1, "anchors": [2_000]})).unwrap();
        assert!(app.dialogs.open_for_command(&app.engine, "clip.elastic_properties"));
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui_state(|ui, app| {
                app.logic(ui.ctx());
                crate::dialogs::show(app, ui.ctx());
            }, app);
        let peaks = |session: &Session| {
            buses.map(|bus| {
                let pcm = soundcraft_mix::render_bus(session, bus, Range::new(0, 8_000), 131);
                let (index, peak) = pcm[0].iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap();
                assert!(peak.abs() > 0.1);
                index as i64
            })
        };
        let before = peaks(h.state().engine.session());
        assert_eq!(before, starts.map(|start| start + transient as i64));
        h.run_steps(3);
        h.get_by_label("Warp Anchors").click();
        h.run_steps(2);
        for (label, value) in [("Transient source offset (samples)", "3000"), ("Target timeline sample", "4500")] {
            h.get_by_role_and_label(egui::Role::TextInput, label).focus();
            h.run_steps(2);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.event(egui::Event::Text(value.into()));
            h.run_steps(2);
        }
        h.get_by_role_and_label(egui::Role::Button, "Move Exterior Transient").click();
        h.run_steps(3);
        assert_eq!(peaks(h.state().engine.session()), [4_500, 4_537]);
        for (_, clip) in clips {
            let session = h.state().engine.session();
            assert!(warp_map(session, session.find_clip(clip).unwrap().1).unwrap().exterior_rendered);
        }
        assert!(h.state_mut().engine.undo());
        assert_eq!(peaks(h.state().engine.session()), before);
    }
}
