use super::{SoundApp, Value, json};

/// The speed ramp's choices in the AudioSuite window: param id, label, default, and (value, name) pairs.
pub(super) const SPEED_RAMP_CHOICES: [(&str, &str, f32, &[(f32, &str)]); 3] = [
    ("change", "Change", 0.0, &[(0.0, "Slow Down"), (1.0, "Speed Up")]),
    ("selection", "Selection", 0.0, &[(0.0, "Fit To"), (1.0, "Extend")]),
    ("fades", "Fades", 1.0, &[(1.0, "On"), (0.0, "Off")]),
];

/// Process-parameter window for the chosen AudioSuite process, with its controls and Render action.
pub(super) fn audiosuite_window(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(process) = app.ui.audiosuite.clone() else { return };
    let mut open = true;
    let title = soundcraft_dsp::plugin_info(&process).map_or_else(|| process.replace('_', " "), |p| p.name.to_string());
    egui::Window::new(format!("AudioSuite · {title}")).open(&mut open).default_width(360.0).show(ctx, |ui| {
        let key = egui::Id::unique(("as_params", process.clone()));
        let mut params: std::collections::BTreeMap<String, f32> = ui.ctx().memory(|m| m.data.get_temp(key)).unwrap_or_default();
        if let Some(info) = soundcraft_dsp::plugin_info(&process) {
            for p in info.params {
                let v = params.entry(p.id.to_string()).or_insert(p.default);
                let mut wide = f64::from(*v);
                crate::widgets::FineSlider::new(&mut wide, f64::from(p.min)..=f64::from(p.max))
                    .text(crate::localization::text(p.name))
                    .default_value(f64::from(p.default))
                    .show(ui);
                *v = wide as f32;
            }
        } else {
            match process.as_str() {
                "normalize" => {
                    let v = params.entry("target_db".into()).or_insert(-0.1);
                    let mut wide = f64::from(*v);
                    crate::widgets::FineSlider::new(&mut wide, -24.0..=0.0).text(crate::localization::text("Peak dB")).default_value(-0.1).show(ui);
                    *v = wide as f32;
                }
                "time_stretch" => {
                    let v = params.entry("ratio".into()).or_insert(1.0);
                    let mut wide = f64::from(*v);
                    crate::widgets::FineSlider::new(&mut wide, 0.25..=4.0)
                        .text(crate::localization::text("Length ratio"))
                        .default_value(1.0)
                        .show(ui);
                    *v = wide as f32;
                }
                "pitch_shift" => {
                    let v = params.entry("semitones".into()).or_insert(0.0);
                    let mut wide = f64::from(*v);
                    crate::widgets::FineSlider::new(&mut wide, -24.0..=24.0).text(crate::localization::text("Semitones")).default_value(0.0).show(ui);
                    *v = wide as f32;
                }
                "speed_ramp" => {
                    for (id, label, default, choices) in SPEED_RAMP_CHOICES {
                        let v = params.entry(id.to_string()).or_insert(default);
                        ui.horizontal(|ui| {
                            ui.label(crate::localization::text(label));
                            for &(value, name) in choices {
                                ui.radio_value(v, value, crate::localization::text(name));
                            }
                        });
                    }
                }
                _ => {
                    ui.label(crate::localization::text("No parameters."));
                }
            }
        }
        ui.ctx().memory_mut(|m| m.data.insert_temp(key, params.clone()));
        let mut handle_seconds = 0.0;
        if soundcraft_engine::cmd::audio_process_supports_handles(&process) {
            let handle_key = egui::Id::unique("audiosuite_handle_seconds");
            handle_seconds = ui.ctx().data(|data| data.get_temp::<f64>(handle_key)).unwrap_or_default();
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Handle length (seconds)"));
                ui.add(egui::DragValue::new(&mut handle_seconds).range(0.0..=60.0).speed(0.01).fixed_decimals(3)).labelled_by(label.id);
            });
            ui.ctx().data_mut(|data| data.insert_temp(handle_key, handle_seconds));
        }
        let hint = if soundcraft_dsp::is_generator(&process) {
            crate::localization::text("Fills the selection on the selected tracks with a new clip.")
        } else {
            crate::localization::text("Processes the selected clips and replaces them with rendered audio.")
        };
        ui.label(egui::RichText::new(hint).small());
        if ui.button(egui::RichText::new(crate::localization::text("Render")).strong()).clicked() {
            let p: serde_json::Map<String, Value> = params.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let _ = app.run("audiosuite.process", json!({"process": process, "params": p, "handle_seconds": handle_seconds}));
        }
    });
    if !open {
        app.ui.audiosuite = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui::vec2;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, Fade, FadeShape, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn rendered_audiosuite_handles_can_be_exposed_by_both_trim_edges() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Handles"));
        let samples: Vec<_> = (0..16_000).map(|i| 0.1 + (i % 997) as f32 / 997.0 * 0.5).collect();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original audio",
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples.clone()] },
            None,
            FileFormat::Wav,
        );
        let mut clip = Clip::audio(s.new_clip_id(), "Interior edit", source, 3_600, 15_000, 4_800);
        clip.fade_in = Fade { len: 64, shape: FadeShape::Linear, curvature: 0.0 };
        clip.fade_out = clip.fade_in;
        let id = clip.id;
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("edit.select", json!({"clips": [id.0]})).unwrap();
        let before = app.engine.session_arc();
        let history = app.engine.undo_history().len();
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Invert");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(Role::SpinButton, "Handle length (seconds)").set_value_accesskit(0.05);
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").hover();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Render").click();
        h.run_steps(2);

        let rendered = h.state().engine.session_arc();
        let after = rendered.find_clip(id).unwrap().1;
        assert_eq!(after.range(), clip.range());
        assert_eq!((after.fade_in, after.fade_out), (clip.fade_in, clip.fade_out));
        assert_eq!(after.source_offset(), 2_400);
        let wet = after.source().unwrap();
        assert_ne!(wet, source);
        assert_eq!(rendered.pool.get(source).unwrap().buffer.channels[0], samples);
        let expected: Vec<_> = samples[1_200..10_800].iter().map(|x| -*x).collect();
        assert_eq!(rendered.pool.get(wet).unwrap().buffer.channels[0], expected);
        assert_eq!(h.state().engine.undo_history().len(), history + 1);

        let range = Range::new(12_600, 22_200);
        let app = h.state_mut();
        app.run("edit.trim_clip", json!({"clip": id.0, "start": range.start, "end": range.end})).unwrap();
        let s = app.engine.session();
        let expanded = s.find_clip(id).unwrap().1;
        assert_eq!(expanded.range(), range);
        assert_eq!(expanded.source(), Some(wet));
        let audible = soundcraft_mix::render_clips(s, track, range);
        assert_eq!(&audible[0][64..expected.len() - 64], &expected[64..expected.len() - 64]);
        assert!(app.engine.undo());
        assert_eq!(app.engine.session(), rendered.as_ref());
        assert!(app.engine.undo());
        assert_eq!(app.engine.session(), before.as_ref());
    }
}
