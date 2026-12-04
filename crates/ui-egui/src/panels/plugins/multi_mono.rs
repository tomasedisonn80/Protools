use super::{SoundApp, Ui, json};
use soundcraft_dsp::PluginInfo;
use soundcraft_model::{Insert, TrackId, multi_mono};

pub(super) fn menu(app: &mut SoundApp, ui: &mut Ui, track: TrackId, slot: usize, insert: &Insert, info: &PluginInfo) {
    let session = app.engine.session();
    let Some(entry) = session.track(track).filter(|track| track.kind.is_audio_path()) else { return };
    let width = soundcraft_mix::insert_processing_width(entry, soundcraft_mix::master_path_width(session, entry), slot);
    if width < 2 || !multi_mono::supported(&insert.plugin) {
        return;
    }
    let mut enabled = multi_mono::enabled(&session.edit, track, slot);
    ui.menu_button(crate::localization::text("Multi-Mono"), |ui| {
        if ui.checkbox(&mut enabled, crate::localization::text("Independent Mono Channels")).changed() {
            let _ = app.run("mix.multi_mono", json!({"track": track, "slot": slot, "value": enabled}));
        }
        if enabled {
            ui.menu_button(crate::localization::text("Link Mono Channels"), |ui| linked_channels(app, ui, track, slot, width));
            for channel in 1..=width {
                ui.menu_button(crate::localized_format!("Channel {}", channel), |ui| {
                    channel_parameters(app, ui, track, slot, channel, insert, info);
                });
            }
        }
    });
}

fn linked_channels(app: &mut SoundApp, ui: &mut Ui, track: TrackId, slot: usize, width: usize) {
    let channels = multi_mono::linked_channels(&app.engine.session().edit, track, slot, width);
    for channel in 1..=width {
        let mut linked = channels.contains(&channel);
        if ui.checkbox(&mut linked, crate::localized_format!("Link Channel {}", channel)).changed() {
            let selected: Vec<_> = (1..=width).filter(|&n| if n == channel { linked } else { channels.contains(&n) }).collect();
            let _ = app.run("mix.multi_mono_link", json!({"track": track, "slot": slot, "channels": selected}));
        }
    }
}

fn channel_parameters(app: &mut SoundApp, ui: &mut Ui, track: TrackId, slot: usize, channel: usize, insert: &Insert, info: &PluginInfo) {
    for param in info.params {
        let assigned = multi_mono::parameter(&app.engine.session().edit, track, slot, channel, param.id);
        let mut value = assigned.unwrap_or_else(|| insert.params.get(param.id).copied().unwrap_or(param.default));
        ui.push_id(param.id, |ui| {
            ui.horizontal(|ui| {
                let heading = ui.label(crate::localization::text(param.name));
                let editor = ui
                    .add(egui::DragValue::new(&mut value).speed((param.max - param.min) / 120.0).range(param.min..=param.max))
                    .labelled_by(heading.id);
                let reset = ui.add_enabled(assigned.is_some(), egui::Button::new(crate::localization::text("Use Shared Value"))).clicked();
                if reset || editor.changed() {
                    let value = (!reset).then_some(value);
                    let _ = app.run(
                        "mix.multi_mono_parameter",
                        json!({"track": track, "slot": slot, "channel": channel, "param": param.id, "value": value}),
                    );
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn built_in_effect_editor_switches_to_independent_mono_channels() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let track = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Split"));
        app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "gain"})).unwrap();
        let info = soundcraft_dsp::plugin_info("gain").unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            move |ui, app: &mut SoundApp| {
                let insert = app.engine.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap().clone();
                menu(app, ui, track, 0, &insert, info);
            },
            app,
        );
        h.run_steps(2);
        h.get_by_label("Multi-Mono").click();
        h.run_steps(2);
        h.get_by_label("Independent Mono Channels").click();
        h.run_steps(2);
        assert!(multi_mono::enabled(&h.state().engine.session().edit, track, 0));
        egui::Popup::close_all(&h.ctx);
        h.run_steps(2);
        h.get_by_label("Multi-Mono").click();
        h.run_steps(2);
        assert!(h.query_all_by_label("Channel 1").count() > 0);
        assert!(h.query_all_by_label("Channel 2").count() > 0);
        h.get_by_label("Link Mono Channels").click();
        h.run_steps(2);
        h.get_by_label("Link Channel 1").click();
        h.run_steps(2);
        assert_eq!(multi_mono::linked_channels(&h.state().engine.session().edit, track, 0, 2), [1]);
    }
}
