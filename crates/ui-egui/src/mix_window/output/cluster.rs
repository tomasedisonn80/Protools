use crate::{SoundApp, localization::text};
use egui::Ui;
use serde_json::{Value, json};
use soundcraft_model::{
    ChannelFormat, Track, TrackKind,
    spatial_cluster::{Orbit, SpatialCluster, world_range},
};

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui, track: &Track, destination: ChannelFormat) {
    if matches!(track.kind, TrackKind::Master | TrackKind::Vca)
        || !SpatialCluster::supports(track.format)
        || destination.channels() <= 2
        || destination.is_ambisonic()
    {
        return;
    }
    let mut cluster = SpatialCluster::read(&app.engine.session().edit, track.id, track.format);
    ui.collapsing(text("Spatial Cluster"), |ui| {
        let mut send = |mut params: Value, field: &str, finished: bool| {
            params["track"] = json!(track.id);
            let merge = format!("spatial:{}:{field}", track.id);
            let _ = app.engine.execute_merged("mix.spatial_cluster", &params, &merge);
            if finished {
                app.engine.end_merge();
            }
        };
        if ui.checkbox(&mut cluster.enabled, text("Use Spatial Cluster")).changed() {
            send(json!({"enabled": cluster.enabled}), "enabled", true);
        }
        if !cluster.enabled {
            return;
        }
        for (axis, (key, label)) in [("x", "Anchor Left / Right"), ("y", "Anchor Back / Front"), ("z", "Anchor Height")].into_iter().enumerate() {
            let (lo, hi) = world_range(axis);
            let edit = field(ui, &mut cluster.anchor[axis], text(label), lo..=hi, 0.01);
            if edit.changed() {
                send(json!({"anchor":{(key):cluster.anchor[axis]}}), label, edit.drag_stopped() || !edit.dragged());
            }
        }
        let edit = field(ui, &mut cluster.angle, text("Rotation (degrees)"), -180.0..=180.0, 1.0);
        if edit.changed() {
            send(json!({"angle":cluster.angle}), "angle", edit.drag_stopped() || !edit.dragged());
        }
        let mut orbit = cluster.orbit;
        egui::ComboBox::from_label(text("Musical Orbit")).selected_text(text(orbit.label())).show_ui(ui, |ui| {
            for choice in Orbit::CHOICES {
                ui.selectable_value(&mut orbit, choice, text(choice.label()));
            }
        });
        if orbit != cluster.orbit {
            send(json!({"orbit":orbit.id()}), "orbit", true);
        }
        for (axis, (key, label)) in [("x", "Width Scale"), ("y", "Depth Scale"), ("z", "Height Scale")].into_iter().enumerate() {
            let edit = field(ui, &mut cluster.scale[axis], text(label), 0.125..=4.0, 0.01);
            if edit.changed() {
                send(json!({"scale":{(key):cluster.scale[axis]}}), label, edit.drag_stopped() || !edit.dragged());
            }
        }
        for (index, speaker) in track.format.speakers().iter().enumerate().filter(|(_, speaker)| !speaker.is_lfe()) {
            let name = speaker.label();
            let label = crate::localized_format!("Channel {name}", name = name);
            ui.push_id(index, |ui| {
                ui.collapsing(label, |ui| {
                    let channel = &mut cluster.channels[index];
                    let link = crate::localized_format!("Link {name} to anchor", name = name);
                    if ui.checkbox(&mut channel.linked, link).changed() {
                        send(json!({"channel":index,"linked":channel.linked}), "link", true);
                        return;
                    }
                    let names = if channel.linked { ["Local X", "Local Y", "Local Z"] } else { ["Room X", "Room Y", "Room Z"] };
                    for (axis, (key, label)) in ["x", "y", "z"].into_iter().zip(names).enumerate() {
                        let (lo, hi) = if channel.linked { (-16.0, 16.0) } else { world_range(axis) };
                        let edit = field(ui, &mut channel.position[axis], text(label), lo..=hi, 0.01);
                        if edit.changed() {
                            send(
                                json!({"channel":index,"position":{(key):channel.position[axis]}}),
                                &format!("{index}:{key}"),
                                edit.drag_stopped() || !edit.dragged(),
                            );
                        }
                    }
                })
            });
        }
    });
}

fn field(ui: &mut Ui, value: &mut f32, label: &str, range: std::ops::RangeInclusive<f32>, speed: f64) -> egui::Response {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).range(range).speed(speed).max_decimals(3)).accessible_name(label)
    })
    .inner
}
