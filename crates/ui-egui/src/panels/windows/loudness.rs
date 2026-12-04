use super::{SoundApp, Ui, json, vec2, win};
use crate::localization::text;
use soundcraft_playback::{LoudnessHistory, LoudnessPoint, LoudnessReading};

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_loudness;
    win(ctx, &mut open, "Loudness Meter", vec2(440.0, 380.0), |ui| {
        ui.label(text("Main Mix"));
        let reading = app.player.as_ref().map(|player| player.loudness());
        if reading.is_none() {
            ui.label(text("No live mix is available."));
        }
        readings(ui, reading.unwrap_or_default());
        if let Some(player) = &app.player {
            history(ui, &player.loudness_history());
        }
        if ui.add_enabled(reading.is_some(), egui::Button::new(text("Reset Loudness"))).clicked() {
            let _ = app.run("meter.loudness_reset", json!({}));
        }
        if reading.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    });
    app.ui.show_loudness = open;
}

fn readings(ui: &mut Ui, readout: LoudnessReading) {
    egui::Grid::new("live_loudness_readings").show(ui, |ui| {
        reading(ui, text("Momentary"), readout.momentary, "LUFS");
        reading(ui, text("Short-term"), readout.short_term, "LUFS");
        reading(ui, text("Integrated"), readout.integrated, "LUFS");
        reading(ui, text("True Peak"), readout.true_peak, "dBTP");
    });
}

fn reading(ui: &mut Ui, label: &str, value: Option<f32>, unit: &str) {
    ui.label(label);
    let display = value.map_or_else(|| "—".to_owned(), |value| format!("{value:.1} {unit}"));
    let reading = ui.label(egui::RichText::new(&display).monospace());
    ui.ctx().accesskit_node_builder(reading.id, |node| {
        node.set_role(egui::Role::Meter);
        node.set_label(label);
        node.set_value(display.as_str());
        if let Some(value) = value {
            node.set_numeric_value(f64::from(value));
        }
    });
    ui.end_row();
}

#[derive(Clone, Copy, Default)]
enum Trace {
    #[default]
    Momentary,
    ShortTerm,
    Integrated,
    TruePeak,
}

impl Trace {
    fn label(self) -> &'static str {
        match self {
            Self::Momentary => text("Momentary"),
            Self::ShortTerm => text("Short-term"),
            Self::Integrated => text("Integrated"),
            Self::TruePeak => text("True Peak"),
        }
    }

    fn point(self, p: &LoudnessPoint) -> Option<(u64, f32)> {
        match self {
            Self::Momentary => p.momentary.map(|value| (p.elapsed_frames, value)),
            Self::ShortTerm => p.short_term.map(|value| (p.elapsed_frames, value)),
            Self::Integrated => p.integrated.map(|value| (p.elapsed_frames, value)),
            Self::TruePeak => p.true_peak_frame.zip(p.true_peak),
        }
    }
}

fn history(ui: &mut Ui, history: &LoudnessHistory) {
    ui.separator();
    let Some(last) = history.points.last().filter(|_| history.sample_rate > 0) else {
        ui.label(text("No loudness history yet."));
        return;
    };
    let rate = f64::from(history.sample_rate);
    let end = (last.elapsed_frames as f64 / rate).max(1.0);
    let start = (end - 60.0).max(0.0);
    let key = ui.scope_id().with("loudness_history_trace");
    let mut choice = ui.ctx().data(|data| data.get_temp::<usize>(key)).unwrap_or_default().min(2);
    let options = [Trace::Momentary, Trace::ShortTerm, Trace::Integrated];
    ui.horizontal(|ui| {
        let label = ui.label(text("Loudness window"));
        let selector = egui::ComboBox::from_id_salt(key).selected_text(options[choice].label()).show_ui(ui, |ui| {
            for (index, trace) in options.into_iter().enumerate() {
                ui.selectable_value(&mut choice, index, trace.label());
            }
        });
        selector.response.labelled_by(label.id);
    });
    ui.ctx().data_mut(|data| data.insert_temp(key, choice));
    plot(ui, history, options[choice], start..end, "LUFS");
    plot(ui, history, Trace::TruePeak, start..end, "dBTP");
    if let Some((sample, db)) = history.points.iter().filter_map(|p| Trace::TruePeak.point(p)).max_by(|a, b| a.1.total_cmp(&b.1)) {
        ui.label(crate::localized_format!("Peak {db:.1} dBTP at {time:.2} s", db = db, time = sample as f64 / rate));
    }
}

fn plot(ui: &mut Ui, history: &LoudnessHistory, trace: Trace, seconds: std::ops::Range<f64>, unit: &str) {
    ui.label(format!("{} · {unit}", trace.label()));
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().max(120.0), 75.0), egui::Sense::hover());
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::Role::Image);
        node.set_label(format!("{} · {unit}", trace.label()));
    });
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 0.0, visuals.faint_bg_color);
    let edge = egui::Rect::from_min_max(egui::pos2(rect.left() + 30.0, rect.top() + 7.0), rect.max - vec2(3.0, 7.0));
    for level in [6.0f32, -30.0, -66.0] {
        let y = edge.top() + ((6.0 - level) / 78.0) * edge.height();
        painter.text(
            egui::pos2(rect.left() + 2.0, y),
            egui::Align2::LEFT_CENTER,
            format!("{level:.0}"),
            egui::FontId::monospace(11.0),
            visuals.text_color(),
        );
        painter.line_segment([egui::pos2(edge.left(), y), egui::pos2(edge.right(), y)], visuals.widgets.noninteractive.bg_stroke);
    }
    let stroke = egui::Stroke::new(1.5, visuals.text_color());
    let rate = f64::from(history.sample_rate);
    let mut previous = None;
    let mut nearest = None::<(f32, f64, f32)>;
    for interval in &history.points {
        let Some((at, value)) = trace.point(interval) else {
            previous = None;
            continue;
        };
        let time = at as f64 / rate;
        if time < seconds.start {
            continue;
        }
        let x = ((time - seconds.start) / (seconds.end - seconds.start)) as f32;
        let y = ((6.0 - value) / 78.0).clamp(0.0, 1.0);
        let point = egui::pos2(edge.left() + x.clamp(0.0, 1.0) * edge.width(), edge.top() + y * edge.height());
        if let Some(last) = previous {
            painter.line_segment([last, point], stroke);
        } else {
            painter.circle_filled(point, 1.5, stroke.color);
        }
        previous = Some(point);
        if let Some(hover) = response.hover_pos() {
            let distance = (point.x - hover.x).abs();
            if nearest.is_none_or(|(other, _, _)| distance < other) {
                nearest = Some((distance, time, value));
            }
        }
    }
    if let Some((_, time, value)) = nearest {
        response.on_hover_text(crate::localized_format!("{time:.2} s · {value:.1} {unit}", time = time, value = value, unit = unit));
    }
    ui.horizontal(|ui| {
        ui.label(format!("{:.1} s", seconds.start));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(format!("{:.1} s", seconds.end)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::SampleRate;

    #[test]
    fn desktop_loudness_window_exposes_playing_pcm_and_reset_to_accessibility() {
        let rate = SampleRate::new(8_000).unwrap();
        let mut session = Session::new("Generated desktop loudness", rate);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let mut pcm: Vec<_> = (0..32_000).map(|index| 0.4 * (std::f32::consts::TAU * (index % 8) as f32 / 8.0).sin()).collect();
        pcm[12_345] = 0.91;
        let buffer = craft_audio::AudioBuffer { sample_rate: rate.hz(), channels: vec![pcm] };
        let source = soundcraft_engine::io::add_source(&mut session, "Generated tone", buffer, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Tone", source, 0, 0, 32_000);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
        let engine = soundcraft_engine::Engine::new(session);
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.run("window.loudness", json!({"value": true})).unwrap();
        app.player.as_ref().unwrap().play(0, None, None);
        let mut pcm_out = [0.0; 800];
        for _ in 0..62 {
            callback(&mut pcm_out);
        }
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(680.0, 460.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(2);
        for label in ["Momentary", "Short-term", "Integrated", "True Peak"] {
            let reading = h.get_by_role_and_label(egui::Role::Meter, label).accesskit_node().numeric_value();
            assert!(reading.is_some_and(|value| value > -60.0 && value < 0.0), "{label} did not report the generated tone");
        }
        let _ = h.get_by_role_and_label(egui::Role::Image, "Momentary · LUFS");
        let _ = h.get_by_role_and_label(egui::Role::Image, "True Peak · dBTP");
        let peak = h
            .state()
            .player
            .as_ref()
            .unwrap()
            .loudness_history()
            .points
            .into_iter()
            .filter(|point| point.true_peak.is_some())
            .max_by(|a, b| a.true_peak.unwrap().total_cmp(&b.true_peak.unwrap()))
            .unwrap();
        assert!(peak.true_peak_frame.unwrap().abs_diff(12_345) <= 8);
        let peak_label = format!("Peak {:.1} dBTP at 1.54 s", peak.true_peak.unwrap());
        let _ = h.get_by_label(&peak_label);
        h.get_by_role_and_label(egui::Role::Button, "Reset Loudness").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(egui::Role::Meter, "Integrated").accesskit_node().numeric_value(), None);
        let _ = h.get_by_label("No loudness history yet.");
    }
}
