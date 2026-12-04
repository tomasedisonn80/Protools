use crate::localization::text;
use egui::{DragValue, Grid, ScrollArea, Ui};
use serde_json::json;
use soundcraft_engine::cmd::ClipGroupGain;
use soundcraft_time::Samples;

#[derive(Debug, Clone)]
pub struct GroupGain(ClipGroupGain);

impl GroupGain {
    pub(super) fn new(mut group: ClipGroupGain) -> Self {
        if group.points.is_empty() {
            group.points = vec![(0, 0.0), (group.length, 0.0)];
        }
        Self(group)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, enter: bool) -> Option<super::DialogCommand> {
        let mut remove = None;
        let removable = self.0.points.len() > 1;
        ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            Grid::new("clip_group_gain_envelope").num_columns(3).striped(true).show(ui, |ui| {
                let offset_label = ui.label(text("Samples from Group Start")).id;
                let gain_label = ui.label(text("Gain (dB)")).id;
                ui.end_row();
                for (index, (at, db)) in self.0.points.iter_mut().enumerate() {
                    ui.add(DragValue::new(at).range(0..=self.0.length)).labelled_by(offset_label);
                    ui.add(DragValue::new(db).range(-144.0..=36.0).speed(0.1).max_decimals(2)).labelled_by(gain_label);
                    ui.push_id(index, |ui| {
                        if ui.add_enabled(removable, egui::Button::new(text("Remove Point"))).clicked() {
                            remove = Some(index);
                        }
                    });
                    ui.end_row();
                }
            });
        });
        if let Some(index) = remove {
            self.0.points.remove(index);
        }
        self.0.points.sort_unstable_by_key(|point| point.0);
        let next = next_offset(&self.0.points, self.0.length);
        if ui.add_enabled(next.is_some(), egui::Button::new(text("Add Point"))).clicked()
            && let Some(at) = next
        {
            self.0.points.push((at, 0.0));
        }
        let unique = self.0.points.windows(2).all(|points| points[0].0 != points[1].0);
        if !unique {
            ui.label(text("Use a different offset for each point."));
        }
        ui.horizontal(|ui| {
            if ui.button(text("Clear Envelope")).clicked() {
                return Some(("clip.clear_group_gain".into(), json!({"clip": self.0.clip})));
            }
            (ui.add_enabled(unique, egui::Button::new(text("Apply"))).clicked() || unique && enter)
                .then(|| ("clip.group_gain".into(), json!({"clip": self.0.clip, "points": self.0.points})))
        })
        .inner
    }
}

fn next_offset(points: &[(Samples, f32)], length: Samples) -> Option<Samples> {
    let start = points.first()?.0;
    let end = points.last()?.0;
    if start > 0 || end < length {
        return Some(if start > 0 { 0 } else { length });
    }
    points
        .windows(2)
        .filter_map(|pair| (pair[1].0 - pair[0].0 > 1).then_some((pair[0].0, pair[1].0)))
        .max_by_key(|(start, end)| end - start)
        .map(|(start, end)| start + (end - start) / 2)
}
