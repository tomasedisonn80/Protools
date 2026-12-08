use crate::{
    SoundApp,
    localization::{error_text, text},
};
use serde_json::json;
use soundcraft_model::{
    TrackId,
    renderer_inputs::{self, Destination},
};

pub(super) fn controls(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    let session = app.engine.session();
    let points = renderer_inputs::switch_lane(session, track);
    if renderer_inputs::switch_bed(session, track).is_none() {
        if !points.is_empty() {
            ui.label(text("Bed/object automation is idle until both renderer inputs are available."));
        }
        return;
    }
    let at = session.edit.selection.start;
    let is_suspended = session.edit.flag(soundcraft_model::AUTOMATION_SUSPENDED);
    let reads = session.track(track).is_some_and(|track| track.mixer.automation_mode.reads());
    let mut requested = None;
    ui.collapsing(text("Bed/Object Automation"), |ui| {
        ui.label(crate::localized_format!("Edit position: {sample} samples", sample = at));
        ui.horizontal_wrapped(|ui| {
            if ui.button(text("Write Bed Switch")).clicked() {
                requested = Some("bed");
            }
            if ui.button(text("Write Object Switch")).clicked() {
                requested = Some("object");
            }
            if ui
                .add_enabled(points.binary_search_by_key(&at, |point| point.at).is_ok(), egui::Button::new(text("Remove Switch at Edit Position")))
                .clicked()
            {
                requested = Some("remove");
            }
        });
        if let Some(operation) = requested
            && let Err(error) = app.run("automation.renderer_switch_point", json!({"track":track,"at":at,"destination":operation}))
        {
            app.ui.status = error_text(&error);
        }
        let points = if requested.is_some() { renderer_inputs::switch_lane(app.engine.session(), track) } else { points };
        let destination = if is_suspended || !reads || points.is_empty() { Destination::Object } else { renderer_inputs::switch_at(&points, at).0 };
        let route = text(match destination {
            Destination::Bed => "Renderer Bed",
            Destination::Object => "Renderer Object",
        });
        let status = crate::localized_format!("At the edit position: {route} · Switch points: {count}", route = route, count = points.len());
        let response = ui.label(&status);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        if is_suspended {
            ui.label(text("Automation is suspended. The assigned object output is active."));
        } else if !reads {
            ui.label(text("Track automation is off. The assigned object output is active."));
        }
        if !points.is_empty() {
            let row_height = ui.text_style_height(&egui::TextStyle::Body);
            egui::ScrollArea::vertical().id_salt("renderer-switch-points").max_height(96.0).show_rows(ui, row_height, points.len(), |ui, rows| {
                for point in &points[rows] {
                    let destination = text(match point.destination {
                        Destination::Bed => "Renderer Bed",
                        Destination::Object => "Renderer Object",
                    });
                    ui.label(crate::localized_format!("{sample} samples · {route}", sample = point.at, route = destination));
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_mix::{MixEngine, render_bus};
    use soundcraft_model::{Clip, FileFormat, Route};
    use soundcraft_time::Range;

    #[test]
    fn renderer_switch_points_send_each_sample_only_to_the_bed_or_the_object() {
        let mut engine = Engine::default();
        engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
        engine.execute("track.new", &json!({"name":"Dialogue","format":"mono"})).unwrap();
        let track = engine.session().track_by_name("Dialogue").unwrap().id;
        engine.execute("mix.assign_renderer_object", &json!({"track":track,"address":1})).unwrap();
        let bed = renderer_inputs::switch_bed(engine.session(), track).unwrap();
        let (_, object) = renderer_inputs::inputs(engine.session()).find(|(address, _)| *address == 1).unwrap();
        let object = object.id;
        let pcm: Vec<f32> = (0..481).map(|frame| (frame + 1) as f32 / 2048.0).collect();
        let session = engine.session_mut();
        let source = soundcraft_engine::io::add_source(
            session,
            "Original ramp",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm.clone()] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Original ramp", source, 0, 0, pcm.len() as i64);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        session.edit.selection = Range::new(137, 137);
        let bed_reference = {
            let mut reference = session.clone();
            reference.track_mut(track).unwrap().mixer.output = Route::Bus(bed);
            reference.edit.set_flag(&format!("object.{track}"), false);
            render_bus(&reference, bed, Range::new(0, pcm.len() as i64), 89)
        };
        let app = SoundApp::new(engine, None, Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(900.0, 750.0))
            .build_ui_state(|ui, app: &mut SoundApp| super::controls(app, ui, track), app);
        h.run_steps(3);
        h.get_by_label("Bed/Object Automation").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Button, "Write Object Switch").focus();
        h.step();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Status, "At the edit position: Renderer Object · Switch points: 1");
        h.state_mut().engine.session_mut().edit.selection = Range::new(389, 389);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Button, "Write Bed Switch").click_accesskit();
        h.run_steps(3);
        h.get_by_label("389 samples · Renderer Bed");
        let session = h.state().engine.session();
        assert_eq!(session.track(track).unwrap().mixer.output, Route::Bus(object));
        let mut mix = MixEngine::new(48_000.0, 128);
        let mut taps = vec![vec![0.0; 128]; 2];
        let mut frame = 0;
        for count in [113, 94, 127, 48, 99] {
            mix.render(session, frame as i64, count, &mut taps);
            let bed_channels = mix.bus_audio(bed).unwrap();
            let object_channels = mix.bus_audio(object).unwrap();
            for i in 0..count {
                let index = frame + i;
                let object_active = (137..389).contains(&index);
                assert_eq!(object_channels[0][i], if object_active { pcm[index] } else { 0.0 }, "object at {index}");
                for (channel, output) in bed_channels.iter().enumerate() {
                    let expected = if object_active { 0.0 } else { bed_reference[channel][index] };
                    assert!((output[i] - expected).abs() < 1e-6, "bed channel {channel} at {index}");
                }
            }
            frame += count;
        }
        assert_eq!(frame, pcm.len());
        assert!(bed_reference.iter().any(|channel| channel[136].abs() > 0.01));
        let mut located = MixEngine::new(48_000.0, 128);
        located.render(session, 250, 16, &mut taps);
        assert_eq!(&located.bus_audio(object).unwrap()[0][..16], &pcm[250..266]);
        assert!(located.bus_audio(bed).unwrap().iter().all(|channel| channel[..16].iter().all(|&sample| sample == 0.0)));
        for mute_by_global_suspend in [true, false] {
            let mut bypass = session.clone();
            if mute_by_global_suspend {
                bypass.edit.set_flag(soundcraft_model::AUTOMATION_SUSPENDED, true);
            } else {
                bypass.track_mut(track).unwrap().mixer.automation_mode = soundcraft_model::AutomationMode::Off;
            }
            let mut mix = MixEngine::new(48_000.0, 128);
            mix.render(&bypass, 70, 24, &mut taps);
            assert_eq!(&mix.bus_audio(object).unwrap()[0][..24], &pcm[70..94]);
            assert!(mix.bus_audio(bed).unwrap().iter().all(|channel| channel[..24].iter().all(|&sample| sample == 0.0)));
        }
        let persisted = soundcraft_model::Session::from_json(&session.to_json().unwrap()).unwrap();
        assert_eq!(renderer_inputs::switch_lane(&persisted, track), renderer_inputs::switch_lane(session, track));
        h.get_by_role_and_label(egui::Role::Button, "Remove Switch at Edit Position").click_accesskit();
        h.run_steps(3);
        assert_eq!(renderer_inputs::switch_lane(h.state().engine.session(), track).len(), 1);
    }
}
