use crate::localization::text;
use crate::theme::{Tokens, bold, regular};
use egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, Ui, Vec2, pos2, vec2};
use soundcraft_model::{ChannelFormat, Speaker};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Perspective {
    #[default]
    Top,
    Side,
    Tilted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RoomGuide {
    #[default]
    Speakers,
    Grid,
    Blank,
}

pub(super) struct Object {
    pub name: String,
    pub position: [f32; 3],
    pub extent: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct View {
    perspective: Perspective,
    guide: RoomGuide,
}

impl View {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(text("Perspective"));
            for (mode, label) in [(Perspective::Top, "Top View"), (Perspective::Side, "Side View"), (Perspective::Tilted, "Tilted View")] {
                ui.selectable_value(&mut self.perspective, mode, text(label));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(text("Room Guide"));
            for (mode, label) in [(RoomGuide::Speakers, "Speakers"), (RoomGuide::Grid, "Room Grid"), (RoomGuide::Blank, "Blank Room")] {
                ui.selectable_value(&mut self.guide, mode, text(label));
            }
        });
    }

    fn project(self, x: f32, y: f32, z: f32) -> Vec2 {
        let z = 2.0 * z.clamp(0.0, 1.0) - 1.0;
        let (x, y) = (x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
        match self.perspective {
            Perspective::Top => vec2(x, -y),
            Perspective::Side => vec2(y, -z),
            Perspective::Tilted => vec2(x, -(0.55 * y + 0.45 * z)),
        }
    }

    pub(super) fn paint(self, painter: &Painter, rect: Rect, format: ChannelFormat, peaks: &[f32], objects: &[Object]) {
        painter.rect_filled(rect, 6.0, Color32::from_rgb(16, 19, 23));
        let center = rect.center();
        let radius = rect.width() * 0.40;
        match self.guide {
            RoomGuide::Speakers => self.speakers(painter, center, radius, format, peaks),
            RoomGuide::Grid => {
                let stroke = Stroke::new(1.0, GRID_COLOR);
                for tick in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                    let offset = radius * tick;
                    painter.line_segment([center + vec2(-radius, offset), center + vec2(radius, offset)], stroke);
                    painter.line_segment([center + vec2(offset, -radius), center + vec2(offset, radius)], stroke);
                }
            }
            RoomGuide::Blank => {}
        }
        if self.guide != RoomGuide::Blank {
            let (front, alignment) = match self.perspective {
                Perspective::Side => (pos2(rect.max.x - 7.0, center.y), Align2::RIGHT_CENTER),
                _ => (pos2(center.x, rect.min.y + 8.0), Align2::CENTER_TOP),
            };
            painter.text(front, alignment, text("front"), regular(9.0), Tokens::current().text_dim);
        }
        for object in objects {
            let [x, y, z] = object.position;
            let pos = center + self.project(x, y, z) * radius;
            if object.extent > 0.0 {
                painter.circle_stroke(pos, 7.0 + object.extent * radius * 0.35, Stroke::new(1.0, Color32::from_rgb(186, 126, 58)));
            }
            let size = if self.perspective == Perspective::Top { 5.0 + z.clamp(0.0, 1.0) * 3.0 } else { 6.0 };
            painter.circle_filled(pos, size, OBJECT_COLOR);
            painter.text(pos + vec2(8.0, 0.0), Align2::LEFT_CENTER, &object.name, regular(9.0), Color32::from_rgb(240, 200, 120));
        }
    }

    fn speakers(self, painter: &Painter, center: Pos2, radius: f32, format: ChannelFormat, peaks: &[f32]) {
        if self.perspective == Perspective::Top {
            painter.circle_stroke(center, radius, Stroke::new(1.0, Color32::from_rgb(60, 68, 78)));
            painter.circle_stroke(center, radius * 0.55, Stroke::new(1.0, Color32::from_rgb(44, 50, 58)));
        }
        for (index, speaker) in format.speakers().iter().enumerate() {
            let level = peaks.get(index).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            let angle = speaker.azimuth().to_radians();
            let (x, y) = if *speaker == Speaker::Lfe { (0.0, -0.2) } else { angle.sin_cos() };
            let z = speaker.elevation().to_radians().sin();
            let ring = if speaker.is_height() && self.perspective == Perspective::Top { radius * 0.55 } else { radius };
            let pos = center + self.project(x, y, z) * ring;
            let glow = Color32::from_rgb(40 + (level * 60.0) as u8, 90 + (level * 140.0) as u8, 70 + (level * 40.0) as u8);
            painter.circle_filled(pos, 9.0 + level * 6.0, glow);
            painter.circle_stroke(pos, 9.0, Stroke::new(1.0, Color32::from_rgb(150, 160, 170)));
            painter.text(pos, Align2::CENTER_CENTER, speaker.label(), bold(8.0), Color32::WHITE);
        }
    }
}

pub(super) const OBJECT_COLOR: Color32 = Color32::from_rgb(240, 180, 60);
pub(super) const GRID_COLOR: Color32 = Color32::from_rgb(55, 72, 85);
