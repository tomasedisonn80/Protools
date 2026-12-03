//! Temporary waveform plots for the proposed clip crossfade.

use crate::theme::Tokens;
use egui::{Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use soundcraft_engine::Engine;
use soundcraft_model::{Clip, FadeShape, Session, SourceAudio};
use soundcraft_time::{Range, Samples};
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Separate,
    Overlay,
    Sum,
}

#[derive(Clone, Copy)]
enum Trace {
    Outgoing,
    Incoming,
    Sum,
}

#[derive(Clone, Copy)]
struct Span {
    low: f32,
    high: f32,
}

impl Span {
    const EMPTY: Self = Self { low: f32::INFINITY, high: f32::NEG_INFINITY };

    fn include(&mut self, sample: f32) {
        self.low = self.low.min(sample);
        self.high = self.high.max(sample);
    }
}

struct Preview {
    outgoing: String,
    incoming: String,
    columns: Vec<[Span; 3]>,
    level: f32,
}

#[derive(Clone)]
struct CachedPreview {
    revision: u64,
    shape: FadeShape,
    result: std::result::Result<Arc<Preview>, &'static str>,
}

pub(super) fn waveform_preview(ui: &mut Ui, engine: &Engine, shape: FadeShape) {
    let cache_id = ui.scope_id().with("crossfade_preview");
    let revision = engine.revision;
    let cached = ui.ctx().data(|d| d.get_temp::<CachedPreview>(cache_id));
    let cached = cached.filter(|c| c.revision == revision && c.shape == shape).unwrap_or_else(|| {
        let cached = CachedPreview { revision, shape, result: build_preview(engine.session(), shape).map(Arc::new) };
        ui.ctx().data_mut(|d| d.insert_temp(cache_id, cached.clone()));
        cached
    });
    let preview = match cached.result {
        Ok(preview) => preview,
        Err(message) => {
            ui.label(crate::localization::text(message));
            return;
        }
    };
    let mode_id = cache_id.with("mode");
    let mut mode = ui.ctx().data(|d| d.get_temp::<Mode>(mode_id)).unwrap_or_default();
    ui.separator();
    ui.label(crate::localization::text("Crossfade Waveforms"));
    ui.horizontal(|ui| {
        for (value, label) in [(Mode::Separate, "Separate"), (Mode::Overlay, "Overlay"), (Mode::Sum, "Sum")] {
            ui.radio_value(&mut mode, value, crate::localization::text(label));
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(mode_id, mode));
    let outgoing = crate::localized_format!("Outgoing: {clip}", clip = preview.outgoing);
    let incoming = crate::localized_format!("Incoming: {clip}", clip = preview.incoming);
    match mode {
        Mode::Separate => {
            ui.label(&outgoing);
            plot(ui, &preview, &[Trace::Outgoing], 56.0, "Outgoing waveform");
            ui.label(&incoming);
            plot(ui, &preview, &[Trace::Incoming], 56.0, "Incoming waveform");
        }
        Mode::Overlay => {
            ui.label(crate::localized_format!("{outgoing} (thick), {incoming} (thin)", outgoing = outgoing, incoming = incoming));
            plot(ui, &preview, &[Trace::Outgoing, Trace::Incoming], 132.0, "Overlaid waveforms");
        }
        Mode::Sum => plot(ui, &preview, &[Trace::Sum], 132.0, "Summed waveform"),
    }
}

fn build_preview(s: &Session, shape: FadeShape) -> std::result::Result<Preview, &'static str> {
    let range = s.edit.selection;
    let Some((track, outgoing, incoming)) = s
        .tracks
        .iter()
        .filter(|t| s.edit.selected_tracks.contains(&t.id))
        .find_map(|track| soundcraft_engine::edit::preview_crossfade(s, track.id, range, shape).map(|(a, b)| (track, a, b)))
    else {
        return Err("Select an edit between two audio clips to preview a crossfade.");
    };
    let audio = |clip: &Clip| clip.source().and_then(|id| s.pool.get(id)).filter(|audio| audio.frames() > 0);
    let (Some(a), Some(b)) = (audio(&outgoing), audio(&incoming)) else {
        return Err("Both audio sources must be online to preview the crossfade.");
    };
    let fade_range = Range::new(
        outgoing.end().saturating_sub(outgoing.fade_out.len).min(incoming.start),
        outgoing.end().max(incoming.start.saturating_add(incoming.fade_in.len)),
    );
    let columns = waveform_columns(&outgoing, &incoming, a, b, fade_range, track.channels());
    let level = columns.iter().flatten().fold(1.0f32, |level, span| level.max(span.low.abs()).max(span.high.abs()));
    Ok(Preview { outgoing: outgoing.name, incoming: incoming.name, columns, level })
}

fn waveform_columns(a: &Clip, b: &Clip, a_audio: &SourceAudio, b_audio: &SourceAudio, range: Range, channels: usize) -> Vec<[Span; 3]> {
    // Sample the actual clips in time order, pairing the same channel and sample before summing.
    // Bound the work for unusually long fades, and take every sample in shorter columns.
    const MAX_COLUMNS: Samples = 320;
    const MAX_SAMPLES_PER_COLUMN: Samples = 96;
    let len = range.len();
    let columns = len.min(MAX_COLUMNS);
    let at = |column: Samples| range.start.saturating_add((i128::from(len) * i128::from(column) / i128::from(columns)) as Samples);
    (0..columns)
        .map(|column| {
            let mut spans = [Span::EMPTY; 3];
            let start = at(column);
            let width = at(column + 1).saturating_sub(start);
            let count = width.min(MAX_SAMPLES_PER_COLUMN);
            for i in 0..count {
                let t = start.saturating_add((i128::from(width) * i128::from(i) / i128::from(count)) as Samples);
                for channel in 0..channels.max(1) {
                    let a = faded_sample(a, a_audio, t, channel);
                    let b = faded_sample(b, b_audio, t, channel);
                    spans[Trace::Outgoing as usize].include(a);
                    spans[Trace::Incoming as usize].include(b);
                    let sum = (f64::from(a) + f64::from(b)).clamp(f64::from(f32::MIN), f64::from(f32::MAX));
                    spans[Trace::Sum as usize].include(sum as f32);
                }
            }
            spans
        })
        .collect()
}

fn faded_sample(clip: &Clip, audio: &SourceAudio, at: Samples, channel: usize) -> f32 {
    if clip.muted || !clip.range().contains(at) {
        return 0.0;
    }
    let Some(channel) = channel.checked_rem(audio.buffer.channels.len()).and_then(|c| audio.channel(c)) else { return 0.0 };
    let rel = at - clip.start;
    let stretch = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
    let index = clip.source_offset() as f64 + rel as f64 / stretch;
    let src = |i: f64| if i >= 0.0 { channel.get(i as usize).copied().unwrap_or(0.0) } else { 0.0 };
    let left = index.floor();
    let value = src(left) + (src(left + 1.0) - src(left)) * (index - left) as f32;
    let faded = value * clip.gain_at(rel);
    if faded.is_finite() { faded } else { 0.0 }
}

fn plot(ui: &mut Ui, preview: &Preview, traces: &[Trace], height: f32, label: &str) {
    let width = (ui.ctx().content_rect().width() - 48.0).clamp(160.0, 420.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, crate::localization::text(label)));
    let t = Tokens::current();
    let p = ui.painter().with_clip_rect(rect);
    p.rect(rect, 2.0, t.panel_bg2, Stroke::new(1.0, t.border_light), StrokeKind::Inside);
    let area = rect.shrink(5.0);
    p.hline(area.x_range(), area.center().y, Stroke::new(1.0, t.border_light));
    let scale = area.height() * 0.5 / preview.level;
    let step = area.width() / preview.columns.len().max(1) as f32;
    for &trace in traces {
        let stroke = match trace {
            Trace::Outgoing => Stroke::new(1.5, t.accent),
            Trace::Incoming => Stroke::new(1.0, t.text),
            Trace::Sum => Stroke::new(1.5, t.text),
        };
        for (i, columns) in preview.columns.iter().enumerate() {
            let span = columns[trace as usize];
            let x = area.left() + (i as f32 + 0.5) * step;
            let top = area.center().y - span.high * scale;
            let bottom = (area.center().y - span.low * scale).max(top + 1.0);
            p.line_segment([pos2(x, top), pos2(x, bottom)], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, FileFormat, TrackKind};

    fn pair() -> Engine {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Transitions"));
        let rate = s.sample_rate.hz();
        for (name, samples, offset, start) in
            [("Positive", vec![0.5; 1_200], 0, 0), ("Negative", (0..1_200).map(|i| if i < 360 { -0.25 } else { -0.5 }).collect(), 300, 600)]
        {
            let source = soundcraft_engine::io::add_source(
                &mut s,
                name,
                craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] },
                None,
                FileFormat::Wav,
            );
            let clip = Clip::audio(s.new_clip_id(), name, source, offset, start, 600);
            soundcraft_engine::edit::place_clip(&mut s, track, clip);
        }
        let mut e = Engine::new(s);
        e.execute("edit.select", &json!({"tracks": [track], "start": 440, "end": 760})).unwrap();
        e
    }

    #[test]
    fn crossfade_preview_draws_project_samples_and_sums_after_the_curves() {
        let mut e = pair();
        let before = e.session().clone();
        let linear = build_preview(e.session(), FadeShape::Linear).unwrap();
        let power = build_preview(e.session(), FadeShape::EqualPower).unwrap();
        let peaks = |p: &Preview, side: Trace| p.columns[p.columns.len() / 2][side as usize].high;
        let (a, b, sum) = (peaks(&linear, Trace::Outgoing), peaks(&linear, Trace::Incoming), peaks(&linear, Trace::Sum));
        assert!((a - 0.25).abs() < 1e-5 && (b + 0.125).abs() < 1e-5, "the midpoint halves the two source samples");
        assert!((sum - (a + b)).abs() < 1e-6, "opposite signs must cancel in the sum");
        assert!(peaks(&power, Trace::Sum) > sum, "the sum follows the proposed curve shape");
        assert_eq!(e.session(), &before);

        let track = before.tracks[0].id;
        let (outgoing, incoming) = soundcraft_engine::edit::preview_crossfade(&before, track, before.edit.selection, FadeShape::Linear).unwrap();
        e.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
        assert_eq!(e.session().track(track).unwrap().clips(), &[outgoing, incoming]);
    }

    #[test]
    fn the_fades_shortcut_previews_and_applies_a_crossfade_abutting_the_splice() {
        for range in [Range::new(440, 600), Range::new(600, 760)] {
            let mut e = pair();
            e.execute("edit.select", &json!({"start": range.start, "end": range.end})).unwrap();
            let before = e.session_arc();
            let app = crate::SoundApp::new(e, None, crate::Services::default());
            let mut h = Harness::builder().with_size(vec2(1280.0, 800.0)).with_context_setup(crate::framework::install_headless).build_ui_state(
                |ui, app| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                app,
            );
            h.run_steps(4);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
            h.run_steps(3);
            assert_eq!(h.state().dialogs.open_name(), Some("fades"));
            assert!(h.query_by_label("Outgoing waveform").is_some());
            assert!(h.query_by_label("Incoming waveform").is_some());
            assert_eq!(h.state().engine.session(), before.as_ref());
            h.get_by_role_and_label(Role::Button, "OK").click();
            h.run_steps(2);
            assert_eq!(h.state().dialogs.open_name(), None);
            let clips = h.state().engine.session().tracks[0].clips();
            assert_eq!(clips[0].range().intersect(&clips[1].range()), Some(range));
        }
    }

    #[test]
    fn crossfade_dialog_switches_views_without_an_edit_and_cancel_keeps_the_selection() {
        let e = pair();
        let before = e.session().clone();
        let undo_len = e.undo_history().len();
        let mut app = crate::SoundApp::new(e, None, crate::Services::default());
        crate::menus::invoke_menu(&mut app, "edit.fades_create", "Edit > Fades > Create...");
        let mut h = Harness::builder().with_size(vec2(1280.0, 800.0)).with_context_setup(crate::framework::install_headless).build_ui_state(
            |ui, app| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        assert!(h.query_by_label("Outgoing waveform").is_some());
        assert!(h.query_by_label("Incoming waveform").is_some());
        for (mode, plot) in [("Overlay", "Overlaid waveforms"), ("Sum", "Summed waveform")] {
            h.get_by_role_and_label(Role::RadioButton, mode).click();
            h.run_steps(2);
            assert!(h.query_by_label(plot).is_some());
            assert_eq!(h.state().dialogs.open_name(), Some("fades"));
            assert_eq!(h.state().engine.session(), &before);
        }
        h.get_by_role_and_label(Role::Button, "Cancel").click();
        h.run_steps(2);
        assert_eq!(h.state().dialogs.open_name(), None);
        assert_eq!(h.state().engine.session(), &before);
        assert_eq!(h.state().engine.undo_history().len(), undo_len);
    }
}
