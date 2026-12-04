use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_model::{
    TrackId,
    object_presentation::{HeadphoneRender, ObjectPresentation, SpeakerZone},
};

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    let settings = ObjectPresentation::read(&app.engine.session().edit, track);
    let mut zone = settings.zone;
    egui::ComboBox::from_label(text("Speaker Zone")).selected_text(text(zone.label())).show_ui(ui, |ui| {
        for choice in SpeakerZone::ALL {
            ui.selectable_value(&mut zone, choice, text(choice.label()));
        }
    });
    if zone != settings.zone {
        let _ = app.run("mix.object_presentation", json!({"track":track,"zone":zone.id()}));
    }
    let mut extent = settings.extent * 100.0;
    let response = ui.add(egui::Slider::new(&mut extent, 0.0..=100.0).text(text("Object Extent")).suffix(" %").fixed_decimals(0));
    if response.changed() {
        let _ =
            app.engine.execute_merged("mix.object_presentation", &json!({"track":track,"extent":extent / 100.0}), &format!("object_extent:{track}"));
    }
    if response.drag_stopped() || response.lost_focus() {
        app.engine.end_merge();
    }
    headphones(app, ui, track);
}

fn headphones(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    let current = HeadphoneRender::read(&app.engine.session().edit, track);
    let mut bypass = current.map(|settings| settings.bypass);
    let label = |bypass| match bypass {
        None => text("Renderer Default"),
        Some(false) => text("Virtualize"),
        Some(true) => text("Bypass Virtualization"),
    };
    let mut ratio = current.map_or(HeadphoneRender::DEFAULT_DRR, |settings| settings.direct_to_reverberant_db);
    let mut merge = false;
    let mut finish = false;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt((track, "headphone_render"))
            .selected_text(label(bypass))
            .show_ui(ui, |ui| {
                for mode in [None, Some(false), Some(true)] {
                    ui.selectable_value(&mut bypass, mode, label(mode));
                }
            })
            .response
            .labelled_by(ui.label(text("Headphone Render")).id);
        if bypass == Some(false) {
            let label = ui.label(text("Direct-to-Reverberant Ratio"));
            let control = ui
                .add(egui::DragValue::new(&mut ratio).range(HeadphoneRender::DRR).speed(0.2).suffix(" dB").update_while_editing(false))
                .labelled_by(label.id);
            merge = control.dragged();
            finish = control.drag_stopped() || control.lost_focus();
        }
    });
    let next = bypass.map(|bypass| HeadphoneRender { bypass, direct_to_reverberant_db: ratio });
    if next != current {
        let params = json!({"track":track, "headphone":next});
        if merge {
            let _ = app.engine.execute_merged("mix.object_presentation", &params, &format!("object_headphone:{track}"));
        } else {
            let _ = app.run("mix.object_presentation", params);
        }
    }
    if finish {
        app.engine.end_merge();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn the_panner_sets_and_clears_headphone_delivery_modes_independently() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let path = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Moving cue"));
        let other = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Separate cue"));
        for track in [path, other] {
            app.engine.session_mut().edit.set_flag(&format!("object.{track}"), true);
        }
        HeadphoneRender::store(&mut app.engine.session_mut().edit, other, Some(HeadphoneRender { bypass: false, direct_to_reverberant_db: 12.0 }));
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1000.0, 700.0))
            .build_ui_state(move |ui, app| show(app, ui, path), app);
        h.run_steps(2);
        for (mode, value) in [("Bypass Virtualization", Some(true)), ("Virtualize", Some(false)), ("Renderer Default", None)] {
            if h.query_by_role_and_label(egui::Role::Button, mode).is_none() {
                h.get_by_role_and_label(egui::Role::ComboBox, "Headphone Render").click();
                h.run_steps(3);
            }
            h.get_by_role_and_label(egui::Role::Button, mode).click_accesskit();
            h.run_steps(3);
            let edit = &h.state().engine.session().edit;
            assert_eq!(HeadphoneRender::read(edit, path).map(|settings| settings.bypass), value);
            assert_eq!(HeadphoneRender::read(edit, other).unwrap().direct_to_reverberant_db, 12.0);
        }
    }
}
