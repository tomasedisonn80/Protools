//! Editable magnitude response for the Clip Effects EQ.

use crate::localization::text;
use crate::theme::{Tokens, regular};
use egui::{Align2, EventFilter, Key, Modifiers, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};
use serde_json::json;
use soundcraft_dsp::{ParamInfo, PluginInfo};
use soundcraft_engine::Engine;
use soundcraft_model::{ClipId, Session};

const MIN_HZ: f32 = 20.0;
const MAX_DB: f32 = 24.0;
const GRAPH_POINTS: usize = 128;

struct Band {
    name: &'static str,
    frequency: &'static str,
    gain: &'static str,
}

const BANDS: [Band; 5] = [
    Band { name: "Low Shelf EQ Band", frequency: "low_shelf_freq", gain: "low_shelf_gain" },
    Band { name: "Low Mid EQ Band", frequency: "low_mid_freq", gain: "low_mid_gain" },
    Band { name: "Mid EQ Band", frequency: "mid_freq", gain: "mid_gain" },
    Band { name: "High Mid EQ Band", frequency: "high_mid_freq", gain: "high_mid_gain" },
    Band { name: "High Shelf EQ Band", frequency: "high_shelf_freq", gain: "high_shelf_gain" },
];

#[derive(Clone, Copy)]
struct Plot {
    rect: Rect,
    max_hz: f32,
}

impl Plot {
    fn point(self, hz: f32, db: f32) -> Pos2 {
        let fraction = (hz.max(MIN_HZ) / MIN_HZ).ln() / (self.max_hz / MIN_HZ).ln();
        pos2(
            egui::lerp(self.rect.x_range(), fraction.clamp(0.0, 1.0)),
            egui::lerp(self.rect.y_range(), (MAX_DB - db.clamp(-MAX_DB, MAX_DB)) / (2.0 * MAX_DB)),
        )
    }

    fn frequency(self, fraction: f32) -> f32 {
        MIN_HZ * (self.max_hz / MIN_HZ).powf(fraction.clamp(0.0, 1.0))
    }

    fn values(self, point: Pos2) -> (f32, f32) {
        let hz = self.frequency((point.x - self.rect.left()) / self.rect.width());
        let db = MAX_DB - 2.0 * MAX_DB * ((point.y - self.rect.top()) / self.rect.height()).clamp(0.0, 1.0);
        (hz, db)
    }
}

pub(super) fn show(engine: &mut Engine, ui: &mut Ui, clip: ClipId, bypassed: bool) {
    let Some(info) = soundcraft_dsp::plugin_info("eq_7band") else { return };
    ui.label(text(if bypassed { "Configured EQ Response (Bypassed)" } else { "EQ Response" }));
    let (canvas, response) = ui.allocate_exact_size(vec2(ui.available_width().max(120.0), 166.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, text("Clip EQ frequency response")));
    let rate = engine.session().sample_rate.hz() as f32;
    let plot =
        Plot { rect: Rect::from_min_max(canvas.min + vec2(29.0, 10.0), canvas.max - vec2(12.0, 21.0)), max_hz: (rate * 0.49).clamp(100.0, 20_000.0) };
    let mut changed = false;
    let mut values = parameters(engine.session(), clip, info);
    for band in &BANDS {
        changed |= interact_band(engine, ui, clip, band, plot, info, &values);
    }
    if changed {
        values = parameters(engine.session(), clip, info);
    }
    draw_plot(ui, canvas, plot, rate, &values, bypassed);
    let tokens = Tokens::current();
    let painter = ui.painter_at(canvas);
    for band in &BANDS {
        let center = plot.point(value(&values, band.frequency), value(&values, band.gain));
        let focused = ui.memory(|memory| memory.has_focus(handle_id(ui, clip, band)));
        painter.circle_filled(center, 5.0, tokens.accent);
        painter.circle_stroke(center, 5.0, Stroke::new(1.0, tokens.counter_bg));
        if focused {
            painter.circle_stroke(center, 8.0, Stroke::new(1.5, tokens.counter_text));
        }
    }
}

fn parameters(session: &Session, clip: ClipId, info: &PluginInfo) -> Vec<(&'static str, f32)> {
    info.params
        .iter()
        .map(|param| {
            let key = format!("clip_fx.{}.eq.{}", clip.0, param.id);
            let value = session.edit.values.get(&key).copied().filter(|value| value.is_finite()).map_or(param.default, |value| value as f32);
            (param.id, value.clamp(param.min, param.max))
        })
        .collect()
}

fn value(params: &[(&str, f32)], key: &str) -> f32 {
    params.iter().find(|(name, _)| *name == key).map_or(0.0, |(_, value)| *value)
}

fn handle_id(ui: &Ui, clip: ClipId, band: &Band) -> egui::Id {
    ui.make_persistent_id(("clip_eq_band", clip.0, band.frequency))
}

fn interact_band(engine: &mut Engine, ui: &mut Ui, clip: ClipId, band: &Band, plot: Plot, info: &PluginInfo, values: &[(&str, f32)]) -> bool {
    let (Some(freq_param), Some(gain_param)) = (info.param(band.frequency), info.param(band.gain)) else { return false };
    let (hz, db) = (value(values, band.frequency), value(values, band.gain));
    let center = plot.point(hz, db);
    let id = handle_id(ui, clip, band);
    let response = ui.interact(Rect::from_center_size(center, Vec2::splat(20.0)), id, Sense::click_and_drag());
    let new_pointer = pointer_values(ui, engine, plot, &response, center);
    let updated = new_pointer
        .or_else(|| keyboard_values(ui, &response, hz, db))
        .map(|(new_hz, new_db)| (param_value(freq_param, new_hz), param_value(gain_param, new_db)))
        .filter(|&(new_hz, new_db)| (new_hz - hz).abs() > 0.01 || (new_db - db).abs() > 0.001)
        .filter(|&next| apply_band(engine, clip, band, next, new_pointer.is_some()));
    let (hz, db) = updated.unwrap_or((hz, db));
    if response.drag_stopped() {
        ui.data_mut(|data| data.remove::<Pos2>(id.with("origin")));
        engine.end_merge();
    }
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::slider(true, f64::from(hz), text(band.name));
        info.current_text_value = Some(crate::localized_format!("{:.0} Hz, {:.1} dB", hz, db));
        info
    });
    response.on_hover_text(crate::localized_format!(
        "{:.0} Hz, {:.1} dB. Left and right arrows change frequency. Up and down arrows change gain.",
        hz,
        db
    ));
    updated.is_some()
}

fn pointer_values(ui: &Ui, engine: &mut Engine, plot: Plot, response: &Response, center: Pos2) -> Option<(f32, f32)> {
    let origin = response.id.with("origin");
    let filter = EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
    if response.clicked() || response.drag_started() {
        ui.memory_mut(|memory| memory.request_focus_with_filter(response.id, filter));
    } else if response.has_focus() {
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
    }
    if response.drag_started() {
        engine.end_merge();
        ui.data_mut(|data| data.insert_temp(origin, center));
    }
    let delta = response.total_drag_delta()?;
    let anchor = ui.data(|data| data.get_temp::<Pos2>(origin)).unwrap_or(center);
    Some(plot.values(anchor + delta))
}

fn keyboard_values(ui: &mut Ui, response: &Response, hz: f32, db: f32) -> Option<(f32, f32)> {
    response
        .has_focus()
        .then(|| {
            ui.input_mut(|input| {
                let x =
                    i32::from(input.consume_key(Modifiers::NONE, Key::ArrowRight)) - i32::from(input.consume_key(Modifiers::NONE, Key::ArrowLeft));
                let y = i32::from(input.consume_key(Modifiers::NONE, Key::ArrowUp)) - i32::from(input.consume_key(Modifiers::NONE, Key::ArrowDown));
                (x != 0 || y != 0).then(|| (hz * 2.0_f32.powf(x as f32 / 12.0), db + y as f32))
            })
        })
        .flatten()
}

fn param_value(param: &ParamInfo, value: f32) -> f32 {
    value.clamp(param.min, param.max)
}

fn apply_band(engine: &mut Engine, clip: ClipId, band: &Band, (hz, db): (f32, f32), merge: bool) -> bool {
    let mut params = serde_json::Map::new();
    params.insert(format!("eq.{}", band.frequency), json!(hz));
    params.insert(format!("eq.{}", band.gain), json!(db));
    let payload = json!({"clips": [clip.0], "params": params});
    let result = if merge {
        engine.execute_merged("clip.effects_set", &payload, &format!("cfx:{}:graph:{}", clip.0, band.frequency))
    } else {
        engine.end_merge();
        engine.execute("clip.effects_set", &payload)
    };
    result.is_ok()
}

fn draw_plot(ui: &Ui, canvas: Rect, plot: Plot, rate: f32, values: &[(&str, f32)], bypassed: bool) {
    let tokens = Tokens::current();
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 4.0, tokens.counter_bg);
    for db in [-24.0_f32, -12.0, 0.0, 12.0, 24.0] {
        let y = plot.point(MIN_HZ, db).y;
        let line_color = if db == 0.0 { tokens.text_dim } else { tokens.border };
        painter.hline(plot.rect.x_range(), y, Stroke::new(1.0, line_color));
        painter.text(pos2(plot.rect.left() - 4.0, y), Align2::RIGHT_CENTER, format!("{db:.0}"), regular(9.0), tokens.counter_text);
    }
    for (hz, label) in [(20.0, "20"), (100.0, "100"), (1000.0, "1k"), (10_000.0, "10k"), (20_000.0, "20k")] {
        if hz <= plot.max_hz {
            let x = plot.point(hz, 0.0).x;
            painter.vline(x, plot.rect.y_range(), Stroke::new(1.0, tokens.border));
            painter.text(pos2(x, plot.rect.bottom() + 4.0), Align2::CENTER_TOP, label, regular(9.0), tokens.counter_text);
        }
    }
    let freqs = std::array::from_fn::<_, GRAPH_POINTS, _>(|index| plot.frequency(index as f32 / (GRAPH_POINTS - 1) as f32));
    let points: Vec<_> = freqs.iter().zip(soundcraft_dsp::eq7_response(values, &freqs, rate)).map(|(&hz, db)| plot.point(hz, db)).collect();
    let color = if bypassed { tokens.text_dim } else { tokens.counter_text };
    painter.add(egui::Shape::line(points, Stroke::new(2.0, color)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton};
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
    use soundcraft_time::Range;
    use std::sync::Arc;

    const PROBES: [f32; 3] = [250.0, 1200.0, 2700.0];
    const TONE_LEVEL: f64 = 0.04;

    fn fixture() -> (Engine, ClipId) {
        let mut session = Session::default();
        session.edit.click = false;
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let clip = session.new_clip_id();
        let source = SourceId(900);
        let audio: Vec<f32> = (0..48_000)
            .map(|frame| {
                PROBES.iter().map(|&hz| (std::f64::consts::TAU * frame as f64 * f64::from(hz) / 48_000.0).sin() * TONE_LEVEL).sum::<f64>() as f32
            })
            .collect();
        session.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![audio] })));
        let lane = session.track_mut(track).unwrap();
        lane.mixer.pan = vec![-1.0];
        lane.playlist_mut().unwrap().clips.push(Clip::audio(clip, "Generated three tones", source, 0, 0, 48_000));
        let mut engine = Engine::new(session);
        engine
            .execute(
                "clip.effects_set",
                &json!({
                    "clip": clip.0,
                    "params": {"eq.mid_freq": 1200.0, "eq.mid_gain": -6.0, "eq.mid_q": 2.0, "eq.low_mid_freq": 250.0, "eq.low_mid_gain": 3.0}
                }),
            )
            .unwrap();
        (engine, clip)
    }

    fn measure(session: &Session) -> Vec<f32> {
        let output = soundcraft_mix::render_range(session, Range::new(0, 48_000), 251);
        let window = &output[0][24_000..];
        PROBES
            .iter()
            .map(|&hz| {
                let (x, y) = window.iter().enumerate().fold((0.0, 0.0), |(x, y), (index, &sample)| {
                    let phase = std::f64::consts::TAU * index as f64 * f64::from(hz) / 48_000.0;
                    (x + f64::from(sample) * phase.cos(), y + f64::from(sample) * phase.sin())
                });
                (20.0 * (2.0 * x.hypot(y) / window.len() as f64 / TONE_LEVEL).log10()) as f32
            })
            .collect()
    }

    fn response_and_playback(engine: &Engine, clip: ClipId) -> Vec<f32> {
        let session = engine.session();
        let info = soundcraft_dsp::plugin_info("eq_7band").unwrap();
        let response = soundcraft_dsp::eq7_response(&parameters(session, clip, info), &PROBES, session.sample_rate.hz() as f32);
        let output = measure(session);
        for (&expected, &actual) in response.iter().zip(&output) {
            assert!((expected - actual).abs() < 0.05, "expected {expected} dB, rendered {actual} dB");
        }
        response
    }

    fn values_for(engine: &Engine, clip: ClipId, band: &Band) -> (f32, f32) {
        let info = soundcraft_dsp::plugin_info("eq_7band").unwrap();
        let values = parameters(engine.session(), clip, info);
        (value(&values, band.frequency), value(&values, band.gain))
    }

    #[test]
    fn dragging_clip_eq_band_changes_its_response_and_undoes_the_whole_gesture() {
        let _palette = crate::theme::lock_test_palette();
        let (engine, clip) = fixture();
        let before = response_and_playback(&engine, clip);
        let before_mid = values_for(&engine, clip, &BANDS[2]);
        let other_parameters = |engine: &Engine| {
            parameters(engine.session(), clip, soundcraft_dsp::plugin_info("eq_7band").unwrap())
                .into_iter()
                .filter(|(key, _)| !matches!(*key, "mid_freq" | "mid_gain"))
                .collect::<Vec<_>>()
        };
        let before_other = other_parameters(&engine);
        let mut harness = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(750.0, 360.0))
            .build_ui_state(move |ui, engine| show(engine, ui, clip, false), engine);
        harness.run_steps(3);

        let label = "Mid EQ Band";
        let start = harness.get_by_label(label).rect().center();
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        harness.event(Event::PointerMoved(start));
        harness.event(button(start, true));
        harness.run_steps(1);
        let midpoint = start + vec2(42.0, -24.0);
        harness.event(Event::PointerMoved(midpoint));
        harness.run_steps(1);
        let middle_mid = values_for(harness.state(), clip, &BANDS[2]);
        assert!(middle_mid.0 > before_mid.0 && middle_mid.1 > before_mid.1);

        let end = start + vec2(82.0, -48.0);
        harness.event(Event::PointerMoved(end));
        harness.run_steps(1);
        harness.event(button(end, false));
        harness.run_steps(2);
        let after_mid = values_for(harness.state(), clip, &BANDS[2]);
        assert!(after_mid.0 > middle_mid.0 && after_mid.1 > middle_mid.1);
        assert_eq!(harness.get_by_label(label).accesskit_node().numeric_value(), Some(f64::from(after_mid.0)));
        assert_eq!(other_parameters(harness.state()), before_other);
        let after = response_and_playback(harness.state(), clip);
        assert!(after[2] > before[2] + 5.0 && after[1] > before[1] + 3.0);

        harness.state_mut().execute("edit.undo", &json!({})).unwrap();
        harness.run_steps(2);
        assert_eq!(values_for(harness.state(), clip, &BANDS[2]), before_mid);
        assert_eq!(response_and_playback(harness.state(), clip), before);

        harness.get_by_label(label).click();
        harness.run_steps(2);
        harness.key_press(Key::ArrowUp);
        harness.run_steps(2);
        assert_eq!(values_for(harness.state(), clip, &BANDS[2]), (before_mid.0, before_mid.1 + 1.0));
        harness.key_press(Key::ArrowRight);
        harness.run_steps(2);
        let keyboard = values_for(harness.state(), clip, &BANDS[2]);
        assert!(keyboard.0 > before_mid.0);
        assert_eq!(keyboard.1, before_mid.1 + 1.0);
        assert_eq!(other_parameters(harness.state()), before_other);
    }
}
