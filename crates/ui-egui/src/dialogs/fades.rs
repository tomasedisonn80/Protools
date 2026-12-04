//! Temporary waveform plots for the proposed clip crossfade.

use crate::theme::Tokens;
use egui::{Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use soundcraft_engine::Engine;
use soundcraft_model::{Clip, FadeShape, Session, SourceAudio};
use soundcraft_time::{Range, Samples};
use std::sync::Arc;

/// A named Fades recipe saved with the application's preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FadePreset {
    shape: FadeShape,
    adjust_existing_shape: bool,
}

pub(super) fn preset_controls(
    ui: &mut Ui,
    app: &mut crate::SoundApp,
    shape: &mut String,
    adjust_existing_shape: &mut bool,
    name: &mut String,
    enter: bool,
) -> bool {
    let label = crate::localization::text;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!app.ui.fade_presets.is_empty(), |ui| {
            ui.menu_button(label("Recall Fade Preset"), |ui| {
                for (name, preset) in &app.ui.fade_presets {
                    if ui.button(name).clicked() {
                        *shape = preset.shape.label().to_lowercase();
                        *adjust_existing_shape = preset.adjust_existing_shape;
                        ui.close();
                    }
                }
            });
        });
        let prompt = label("Fade Preset Name");
        let input = egui::TextEdit::singleline(name).hint_text(prompt).desired_width(140.0).char_limit(soundcraft_model::MAX_NAME_CHARS);
        let input = crate::widgets::named_text_field(ui.add(input), prompt);
        let save_with_enter = enter && (input.has_focus() || input.lost_focus());
        let preset = FadeShape::from_id(shape).map(|shape| FadePreset { shape, adjust_existing_shape: *adjust_existing_shape });
        let trimmed_name = name.trim();
        let can_save = preset.is_some() && !trimmed_name.is_empty() && !trimmed_name.chars().any(char::is_control);
        let action = if app.ui.fade_presets.contains_key(trimmed_name) { "Update Fade Preset" } else { "Save Fade Preset" };
        let save = ui.add_enabled(can_save, egui::Button::new(label(action))).clicked();
        if can_save
            && (save || save_with_enter)
            && let Some(preset) = preset
        {
            let previous = app.ui.fade_presets.insert(trimmed_name.to_owned(), preset);
            app.recent_changed |= previous != Some(preset);
            name.clear();
        }
        save_with_enter
    })
    .inner
}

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
    adjust_existing: bool,
    result: std::result::Result<Arc<Preview>, &'static str>,
}

pub(super) fn audition_controls(ui: &mut Ui, app: &mut crate::SoundApp, shape: FadeShape, adjust_existing: bool) {
    let available = !app.is_playing() && app.player.as_ref().is_some_and(|player| !player.silent);
    ui.horizontal(|ui| {
        if ui.add_enabled(available, egui::Button::new(crate::localization::text("Audition"))).clicked() {
            super::stop_fade_audition(app);
            if let Err(error) = start_audition(app, shape, adjust_existing) {
                app.ui.status = crate::localization::text(error).into();
            }
        }
        if ui.add_enabled(app.dialogs.fade_audition, egui::Button::new(crate::localization::text("Stop Audition"))).clicked() {
            super::stop_fade_audition(app);
        }
    });
}

fn start_audition(app: &mut crate::SoundApp, shape: FadeShape, adjust_existing: bool) -> std::result::Result<(), &'static str> {
    let Some(player) = &app.player else { return Err("No audio output is available for audition.") };
    let mut preview = app.engine.session().clone();
    let range = preview.edit.selection;
    let apply = if adjust_existing { soundcraft_engine::edit::reshape_crossfades } else { soundcraft_engine::edit::create_fades };
    // Apply the same change as OK to a private snapshot. The audio pool's buffers remain shared.
    for track in preview.edit.selected_tracks.clone() {
        if preview.track(track).is_none_or(|track| track.kind != soundcraft_model::TrackKind::Audio || track.inactive)
            || apply(&mut preview, track, range, shape) == 0
        {
            continue;
        }
        if !preview.track(track).is_some_and(|track| {
            track
                .clips()
                .iter()
                .filter(|clip| clip.is_audio() && !clip.muted && clip.range().overlaps(&range))
                .all(|clip| clip.source().and_then(|source| preview.pool.get(source)).is_some_and(|audio| audio.frames() > 0))
        }) {
            return Err("Audio sources must be online to audition a fade.");
        }
        if player.audition_track_range(&preview, track, range) {
            app.dialogs.fade_audition = true;
            return Ok(());
        }
    }
    Err("Select an audio fade or crossfade to audition.")
}

pub(super) fn waveform_preview(ui: &mut Ui, engine: &Engine, shape: FadeShape, adjust_existing: bool) {
    let cache_id = ui.scope_id().with("crossfade_preview");
    let revision = engine.revision;
    let cached = ui.ctx().data(|d| d.get_temp::<CachedPreview>(cache_id));
    let cached = cached.filter(|c| c.revision == revision && c.shape == shape && c.adjust_existing == adjust_existing).unwrap_or_else(|| {
        let cached =
            CachedPreview { revision, shape, adjust_existing, result: build_preview(engine.session(), shape, adjust_existing).map(Arc::new) };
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

fn build_preview(s: &Session, shape: FadeShape, adjust_existing: bool) -> std::result::Result<Preview, &'static str> {
    let range = s.edit.selection;
    if let Some((track, plan)) = s
        .tracks
        .iter()
        .filter(|track| s.edit.selected_tracks.contains(&track.id))
        .find_map(|track| soundcraft_engine::edit::preview_group_crossfade(s, track.id, range, shape, adjust_existing).map(|plan| (track, plan)))
    {
        return grouped_preview(s, track.channels(), plan);
    }
    let propose = if adjust_existing { soundcraft_engine::edit::preview_reshaped_crossfade } else { soundcraft_engine::edit::preview_crossfade };
    let Some((track, mut outgoing, mut incoming)) = s
        .tracks
        .iter()
        .filter(|t| s.edit.selected_tracks.contains(&t.id))
        .find_map(|track| propose(s, track.id, range, shape).map(|(a, b)| (track, a, b)))
    else {
        return Err(if adjust_existing {
            "Select one or more existing crossfades to preview a shape change."
        } else {
            "Select an edit between two audio clips to preview a crossfade."
        });
    };
    let audio = |clip: &Clip| clip.source().and_then(|id| s.pool.get(id)).filter(|audio| audio.frames() > 0);
    let (Some(a), Some(b)) = (audio(&outgoing), audio(&incoming)) else {
        return Err("Both audio sources must be online to preview the crossfade.");
    };
    for clip in [&mut outgoing, &mut incoming] {
        if soundcraft_model::clip_gain::bypassed(&s.edit, clip.id) {
            clip.gain_db = 0.0;
            clip.gain_env.clear();
        }
    }
    let fade_range = Range::new(
        outgoing.end().saturating_sub(outgoing.fade_out.len).min(incoming.start),
        outgoing.end().max(incoming.start.saturating_add(incoming.fade_in.len)),
    );
    let columns = waveform_columns(s, (&outgoing, &incoming), (a, b), fade_range, track.channels());
    let level = columns.iter().flatten().fold(1.0f32, |level, span| level.max(span.low.abs()).max(span.high.abs()));
    Ok(Preview { outgoing: outgoing.name, incoming: incoming.name, columns, level })
}

fn grouped_preview(
    s: &Session,
    channels: usize,
    mut plan: soundcraft_engine::edit::GroupCrossfadePreview,
) -> std::result::Result<Preview, &'static str> {
    let source = |clip: &Clip| clip.source().and_then(|id| s.pool.get(id)).filter(|audio| audio.frames() > 0);
    for clip in plan.members.iter_mut().chain(std::iter::once(&mut plan.neighbor)) {
        if soundcraft_model::clip_gain::bypassed(&s.edit, clip.id) {
            clip.gain_db = 0.0;
            clip.gain_env.clear();
        }
    }
    let neighbor = source(&plan.neighbor).ok_or("Both audio sources must be online to preview the crossfade.")?;
    let members: Vec<_> = plan
        .members
        .iter()
        .filter_map(|clip| source(clip).map(|audio| (clip, audio, fade_offsets(s, clip), soundcraft_model::clip_group::gains(s, clip.group).collect::<Vec<_>>())))
        .collect();
    if members.is_empty() {
        return Err("Both audio sources must be online to preview the crossfade.");
    }
    let neighbor_offsets = fade_offsets(s, &plan.neighbor);
    let columns = sampled_columns(plan.curve.range, channels, |at, channel| {
        let group = members
            .iter()
            .map(|(clip, audio, offsets, envelopes)| {
                envelopes.iter().fold(faded_sample(clip, audio, at, channel, *offsets), |sample, envelope| sample * envelope.gain(at))
            })
            .sum::<f32>()
            * plan.curve.gain(at);
        let other = faded_sample(&plan.neighbor, neighbor, at, channel, neighbor_offsets);
        if plan.curve.incoming { (other, group) } else { (group, other) }
    });
    let level = columns.iter().flatten().fold(1.0f32, |level, span| level.max(span.low.abs()).max(span.high.abs()));
    let name = plan.neighbor.name;
    let group = crate::localization::text("Clip Group").to_owned();
    let (outgoing, incoming) = if plan.curve.incoming { (name, group) } else { (group, name) };
    Ok(Preview { outgoing, incoming, columns, level })
}

fn fade_offsets(s: &Session, clip: &Clip) -> (Samples, Samples) {
    (soundcraft_model::clip_gain::fade_offset(&s.edit, clip, true), soundcraft_model::clip_gain::fade_offset(&s.edit, clip, false))
}

fn waveform_columns(
    s: &Session,
    (a, b): (&Clip, &Clip),
    (a_audio, b_audio): (&SourceAudio, &SourceAudio),
    range: Range,
    channels: usize,
) -> Vec<[Span; 3]> {
    let (a_offsets, b_offsets) = (fade_offsets(s, a), fade_offsets(s, b));
    sampled_columns(range, channels, |at, channel| {
        (faded_sample(a, a_audio, at, channel, a_offsets), faded_sample(b, b_audio, at, channel, b_offsets))
    })
}

fn sampled_columns(range: Range, channels: usize, read: impl Fn(Samples, usize) -> (f32, f32)) -> Vec<[Span; 3]> {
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
                    let (a, b) = read(t, channel);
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

fn faded_sample(clip: &Clip, audio: &SourceAudio, at: Samples, channel: usize, offsets: (Samples, Samples)) -> f32 {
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
    let faded = value * soundcraft_model::clip_gain::at_with_fade_offsets(clip, rel, (clip.fade_in, clip.fade_out), offsets, false);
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
        let linear = build_preview(e.session(), FadeShape::Linear, false).unwrap();
        let power = build_preview(e.session(), FadeShape::EqualPower, false).unwrap();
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
    fn fades_dialog_reshapes_selected_crossfades_in_one_undo_without_changing_lengths() {
        let mut e = pair();
        let s = e.session_mut();
        let track = s.tracks[0].id;
        let original = s.tracks[0].clips().to_vec();
        for offset in [1_400, 2_800] {
            for mut clip in original.iter().cloned() {
                clip.id = s.new_clip_id();
                clip.start += offset;
                soundcraft_engine::edit::place_clip(s, track, clip);
            }
        }
        for (start, end) in [(440, 760), (1_900, 2_100), (3_290, 3_510)] {
            e.execute("edit.fades_create", &json!({"start": start, "end": end, "shape": "linear"})).unwrap();
        }
        {
            let clips = &mut e.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips;
            clips[0].fade_out.curvature = 0.25;
            clips[3].fade_in.curvature = -0.4;
        }
        e.execute("edit.select", &json!({"start": 400, "end": 2_200})).unwrap();
        let before = e.session_arc();
        let history = e.undo_history().len();
        let mut expected = before.tracks[0].clips().to_vec();
        assert_eq!((expected[0].fade_out.len, expected[2].fade_out.len, expected[4].fade_out.len), (320, 200, 220));
        for index in [0, 2] {
            expected[index].fade_out.shape = FadeShape::SCurve;
            expected[index + 1].fade_in.shape = FadeShape::SCurve;
        }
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
        h.get_by_role_and_label(Role::CheckBox, "Adjust Existing Crossfade Shape").click();
        h.run_steps(4);
        h.get_by_role_and_label(Role::RadioButton, "S-Curve").hover();
        h.run_steps(2);
        h.get_by_role_and_label(Role::RadioButton, "S-Curve").click();
        h.run_steps(2);
        assert!(
            matches!(h.state().dialogs.open, Some(crate::dialogs::Dialog::Fades { ref shape, adjust_existing_shape: true, .. }) if shape == "s-curve")
        );
        assert!(h.query_by_label("Outgoing waveform").is_some());
        assert!(h.query_by_label("Incoming waveform").is_some());
        assert_eq!(h.state().engine.session(), before.as_ref());

        h.get_by_role_and_label(Role::Button, "OK").click();
        h.run_steps(2);
        assert_eq!(h.state().engine.session().tracks[0].clips(), expected);
        assert_eq!(h.state().engine.undo_history().len(), history + 1);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(h.state().engine.session(), before.as_ref());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fades_dialog_auditions_the_proposed_curve_and_cancels_remaining_audio() {
        for (range, expected) in [(Range::new(0, 160), 0.25_f32), (Range::new(440, 760), 0.3125)] {
            let mut e = pair();
            e.execute("edit.select", &json!({"start": range.start, "end": range.end})).unwrap();
            let before = e.session_arc();
            let history = e.undo_history().len();
            let (player, mut render) = soundcraft_playback::Player::callback_fixture(before.clone());
            player.locate(123);
            let app = crate::SoundApp::new(e, Some(player), crate::Services::default());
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
            h.get_by_role_and_label(Role::RadioButton, "Linear").click();
            h.run_steps(2);
            h.get_by_role_and_label(Role::Button, "Audition").click();
            h.run_steps(2);
            let mut pcm = [0.0; 192];
            render(&mut pcm);
            assert!((pcm[160] - expected).abs() < 1e-6);
            assert_eq!(pcm[160], pcm[161]);
            assert!(Arc::ptr_eq(&h.state().engine.session_arc(), &before));
            assert_eq!(h.state().engine.undo_history().len(), history);

            h.get_by_role_and_label(Role::Button, "Cancel").click();
            h.run_steps(2);
            render(&mut pcm);
            assert_eq!(pcm, [0.0; 192]);
            assert_eq!(h.state().dialogs.open_name(), None);
            let player = h.state().player.as_ref().unwrap();
            assert!(!player.is_playing());
            assert_eq!(player.position(), 123);
            assert!(Arc::ptr_eq(&h.state().engine.session_arc(), &before));
            assert_eq!(h.state().engine.undo_history().len(), history);
        }
    }

    #[test]
    fn named_fade_preset_reloads_into_a_fresh_dialog_and_applies_the_saved_recipe() {
        const PRESET: &str = "Dialogue transition";
        let open_fades = |engine, settings| {
            let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
            app.ui = settings;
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
            h
        };

        let mut h = open_fades(pair(), crate::UiState::default());
        let unchanged = h.state().engine.session_arc();
        h.get_by_role_and_label(Role::CheckBox, "Adjust Existing Crossfade Shape").click();
        h.run_steps(4);
        h.get_by_role_and_label(Role::RadioButton, "S-Curve").hover();
        h.run_steps(2);
        h.get_by_role_and_label(Role::RadioButton, "S-Curve").click();
        h.run_steps(2);
        assert!(
            matches!(h.state().dialogs.open, Some(crate::dialogs::Dialog::Fades { ref shape, adjust_existing_shape: true, .. }) if shape == "s-curve")
        );
        h.get_by_role_and_label(Role::TextInput, "Fade Preset Name").focus();
        h.step();
        h.event(egui::Event::Text(PRESET.into()));
        h.step();
        h.get_by_role_and_label(Role::Button, "Save Fade Preset").click();
        h.run_steps(2);
        assert_eq!(h.state().dialogs.open_name(), Some("fades"));
        assert!(Arc::ptr_eq(&unchanged, &h.state().engine.session_arc()));
        assert!(h.state_mut().take_recent_changed());
        let saved = serde_json::to_vec(&h.state().ui).unwrap();
        h.get_by_role_and_label(Role::Button, "Cancel").click();
        h.run_steps(2);

        let mut fresh = pair();
        fresh.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
        let mut expected = fresh.session().tracks[0].clips().to_vec();
        expected[0].fade_out.shape = FadeShape::SCurve;
        expected[1].fade_in.shape = FadeShape::SCurve;
        let mut reopened = open_fades(fresh, serde_json::from_slice(&saved).unwrap());
        let before_recall = reopened.state().engine.session_arc();
        let history = reopened.state().engine.undo_history().len();
        reopened.get_by_label("Recall Fade Preset").click();
        reopened.run_steps(4);
        reopened.get_by_label(PRESET).hover();
        reopened.run_steps(2);
        reopened.get_by_label(PRESET).click();
        reopened.run_steps(2);
        assert!(
            matches!(reopened.state().dialogs.open, Some(crate::dialogs::Dialog::Fades { ref shape, adjust_existing_shape: true, .. }) if shape == "s-curve")
        );
        assert!(reopened.query_by_label("Outgoing waveform").is_some());
        assert!(Arc::ptr_eq(&before_recall, &reopened.state().engine.session_arc()));
        // Recall opens the waveform preview and moves the action row. Let the pointer leave
        // the popup on its own frame, then press the button at the current position.
        reopened.get_by_role_and_label(Role::Button, "OK").hover();
        reopened.run_steps(2);
        reopened.get_by_role_and_label(Role::Button, "OK").click();
        reopened.run_steps(2);
        assert_eq!(reopened.state().dialogs.open_name(), None);
        assert_eq!(reopened.state().engine.session().tracks[0].clips(), expected);
        assert_eq!(reopened.state().engine.undo_history().len(), history + 1);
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
