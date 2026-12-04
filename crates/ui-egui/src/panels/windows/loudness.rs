use super::{SoundApp, Ui, json, vec2, win};
use crate::localization::text;
use soundcraft_playback::LoudnessReading;

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_loudness;
    win(ctx, &mut open, "Loudness Meter", vec2(360.0, 155.0), |ui| {
        ui.label(text("Main Mix"));
        let reading = app.player.as_ref().map(|player| player.loudness());
        if reading.is_none() {
            ui.label(text("No live mix is available."));
        }
        readings(ui, reading.unwrap_or_default());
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
        let pcm = (0..32_000).map(|index| 0.4 * (std::f32::consts::TAU * (index % 8) as f32 / 8.0).sin()).collect();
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
            .with_size(vec2(620.0, 320.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(2);
        for label in ["Momentary", "Short-term", "Integrated", "True Peak"] {
            let reading = h.get_by_role_and_label(egui::Role::Meter, label).accesskit_node().numeric_value();
            assert!(reading.is_some_and(|value| value > -60.0 && value < 0.0), "{label} did not report the generated tone");
        }
        h.get_by_role_and_label(egui::Role::Button, "Reset Loudness").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(egui::Role::Meter, "Integrated").accesskit_node().numeric_value(), None);
    }
}
