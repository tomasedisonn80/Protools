use super::{SoundApp, Ui, plugin_window_id};
use soundcraft_model::TrackId;

type Target = (TrackId, usize);

pub(super) fn window_id(app: &mut SoundApp, target: Target) -> egui::Id {
    if let Some(&id) = app.plugin_window_ids.get(&target) {
        return id;
    }
    let base = plugin_window_id(target.0, target.1);
    let mut id = base;
    let mut suffix = 0;
    // The original window may still use this ID after being retargeted.
    while app.plugin_window_ids.values().any(|&assigned| assigned == id) {
        suffix += 1;
        id = base.with(suffix);
    }
    app.plugin_window_ids.insert(target, id);
    id
}

pub(super) fn select(app: &SoundApp, ui: &mut Ui, current: Target, track_name: &str, place: &str) -> Option<Target> {
    let mut picked = None;
    let response = ui.menu_button(crate::localization::text("Editor Target"), |ui| {
        for track in &app.engine.session().tracks {
            let instrument = track.instrument.iter().map(|insert| (soundcraft_mix::INSTRUMENT_SLOT, insert));
            let inserts = track.mixer.inserts.iter().enumerate().filter_map(|(slot, insert)| Some((slot, insert.as_ref()?)));
            for (slot, insert) in instrument.chain(inserts) {
                let Some(info) = crate::mix_window::plugin_info(&insert.plugin) else { continue };
                let target = (track.id, slot);
                let enabled = target == current || !app.ui.plugin_windows.contains(&target);
                let place = if slot == soundcraft_mix::INSTRUMENT_SLOT {
                    crate::localization::text("Instrument").to_owned()
                } else {
                    char::from(b'A' + slot as u8).to_string()
                };
                let name = crate::localization::text(info.name);
                let label = format!("{} · {place} · {name}", track.name);
                ui.push_id((track.id.0, slot), |ui| {
                    if ui.add_enabled(enabled, egui::Button::selectable(target == current, label)).clicked() {
                        picked = (target != current).then_some(target);
                        ui.close();
                    }
                });
            }
        }
    });
    response.response.ctx.accesskit_node_builder(response.response.id, |node| {
        node.set_label(crate::localized_format!("Editor Target for {}, slot {}", track_name, place));
    });
    picked
}

pub(super) fn retarget(app: &mut SoundApp, from: Target, to: Target, id: egui::Id) {
    if let Some(player) = &app.player
        && player.editor_open(from.0, from.1)
    {
        let states = player.capture_states_of(&[from]);
        player.close_editor(from.0, from.1);
        app.store_plugin_states(states);
    }
    app.plugin_window_ids.remove(&from);
    app.plugin_window_ids.insert(to, id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, LayerId, Modifiers, Order, PointerButton, pos2, vec2};
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn a_plugin_editor_retargets_in_place_and_edits_only_its_new_slot() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let first = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("First"));
        let second = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Second"));
        let other = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Other"));
        for (track, slot, plugin, gain) in [(first, 0, "gain", -10.0), (second, 1, "gain", -24.0), (other, 0, "eq_1band", 0.0)] {
            let params = if plugin == "gain" { json!({"gain": gain}) } else { json!({}) };
            app.run("mix.insert", json!({"track": track, "slot": slot, "plugin": plugin, "params": params})).unwrap();
        }
        app.ui.plugin_windows = vec![(first, 0), (other, 0)];
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(1600.0, 1000.0))
            .build_ui_state(|ui, app: &mut SoundApp| super::super::plugin_windows(app, ui.ctx()), app);
        h.run_steps(4);
        let first_id = h.state().plugin_window_ids[&(first, 0)];
        let other_id = h.state().plugin_window_ids[&(other, 0)];
        for (id, position) in [(first_id, pos2(80.0, 120.0)), (other_id, pos2(850.0, 120.0))] {
            let mut state = egui::AreaState::load(&h.ctx, id).unwrap();
            state.pivot_pos = Some(position);
            h.ctx.memory_mut(|m| m.areas_mut().set_state(LayerId::new(Order::Middle, id), state));
        }
        h.run_steps(3);
        let position = h.ctx.memory(|m| m.area_rect(first_id)).unwrap().min;
        let other_before = h.state().engine.session().track(other).unwrap().mixer.inserts[0].clone();
        let menu = h.get_by_label("Editor Target for First, slot a").rect().center();
        assert_eq!(h.ctx.layer_id_at(menu).map(|layer| layer.id), Some(first_id));
        h.event(Event::PointerMoved(menu));
        h.run_steps(1);
        h.event(Event::PointerButton { pos: menu, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.run_steps(1);
        h.event(Event::PointerButton { pos: menu, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
        h.get_by_label("Second · B · Gain").click();
        h.run_steps(4);

        assert_eq!(h.state().ui.plugin_windows, [(second, 1), (other, 0)]);
        assert_eq!(h.state().plugin_window_ids[&(second, 1)], first_id);
        assert_eq!(h.state().plugin_window_ids[&(other, 0)], other_id);
        assert_eq!(h.ctx.memory(|m| m.area_rect(first_id)).unwrap().min, position);
        let _ = h.get_by_label("Editor Target for Second, slot b");
        let _ = h.get_by_label("Editor Target for Other, slot a");
        let rail = h
            .query_all_by_role(egui::Role::Slider)
            .map(|node| node.rect())
            .find(|rect| h.ctx.memory(|m| m.area_rect(first_id)).unwrap().contains_rect(*rect))
            .unwrap();
        let from = rail.center();
        let to = from + vec2(35.0, 0.0);
        h.event(Event::PointerMoved(from));
        h.run_steps(1);
        h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.run_steps(1);
        h.event(Event::PointerMoved(to));
        h.run_steps(2);
        h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        let session = h.state().engine.session();
        assert_eq!(session.track(first).unwrap().mixer.inserts[0].as_ref().unwrap().params["gain"], -10.0);
        assert_ne!(session.track(second).unwrap().mixer.inserts[1].as_ref().unwrap().params["gain"], -24.0);
        assert_eq!(session.track(other).unwrap().mixer.inserts[0], other_before);
    }
}
