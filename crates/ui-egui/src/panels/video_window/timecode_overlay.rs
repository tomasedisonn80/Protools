//! Display settings for the Video window's timecode overlay.

use crate::{localization::text, theme::mono};
use egui::{Align2, Color32, Rect, Sense, Ui, vec2};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Position {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
}

impl Position {
    const CHOICES: [(Self, &'static str); 6] = [
        (Self::TopLeft, "Top left"),
        (Self::TopCenter, "Top center"),
        (Self::TopRight, "Top right"),
        (Self::BottomLeft, "Bottom left"),
        (Self::BottomCenter, "Bottom center"),
        (Self::BottomRight, "Bottom right"),
    ];

    fn align(self) -> Align2 {
        match self {
            Self::TopLeft => Align2::LEFT_TOP,
            Self::TopCenter => Align2::CENTER_TOP,
            Self::TopRight => Align2::RIGHT_TOP,
            Self::BottomLeft => Align2::LEFT_BOTTOM,
            Self::BottomCenter => Align2::CENTER_BOTTOM,
            Self::BottomRight => Align2::RIGHT_BOTTOM,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Size {
    #[default]
    Automatic,
    Small,
    Medium,
    Large,
}

impl Size {
    const CHOICES: [(Self, &'static str); 4] =
        [(Self::Automatic, "Automatic"), (Self::Small, "Small"), (Self::Medium, "Medium"), (Self::Large, "Large")];

    fn points(self, height: f32) -> f32 {
        match self {
            Self::Automatic => (height / 12.0).clamp(10.0, 36.0),
            Self::Small => 14.0,
            Self::Medium => 24.0,
            Self::Large => 36.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Foreground {
    #[default]
    White,
    Amber,
    Black,
}

impl Foreground {
    const CHOICES: [(Self, &'static str); 3] = [(Self::White, "White"), (Self::Amber, "Amber"), (Self::Black, "Black")];

    fn colors(self) -> (Color32, Color32) {
        let dark = Color32::from_black_alpha(200);
        match self {
            Self::White => (Color32::WHITE, dark),
            Self::Amber => (Color32::from_rgb(255, 211, 106), dark),
            Self::Black => (Color32::BLACK, Color32::from_white_alpha(225)),
        }
    }
}

/// Saved appearance settings for the timecode overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoTimecodeStyle {
    position: Position,
    size: Size,
    foreground: Foreground,
    #[serde(deserialize_with = "opacity_percentage")]
    opacity_percent: u8,
}

impl Default for VideoTimecodeStyle {
    fn default() -> Self {
        Self { position: Position::default(), size: Size::default(), foreground: Foreground::default(), opacity_percent: 100 }
    }
}

fn opacity_percentage<'de, D: serde::Deserializer<'de>>(value: D) -> Result<u8, D::Error> {
    let percent = u8::deserialize(value)?;
    if percent > 100 {
        return Err(serde::de::Error::custom("timecode opacity_percent must be 0 to 100"));
    }
    Ok(percent)
}

fn choose<T: Copy + PartialEq>(ui: &mut Ui, title: &str, value: &mut T, choices: &[(T, &str)]) {
    let label = choices.iter().find(|(choice, _)| choice == value).map_or("", |(_, label)| *label);
    egui::ComboBox::from_label(text(title)).selected_text(text(label)).show_ui(ui, |ui| {
        for &(choice, label) in choices {
            ui.selectable_value(value, choice, text(label));
        }
    });
}

impl VideoTimecodeStyle {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        ui.collapsing(text("Timecode appearance"), |ui| {
            ui.horizontal_wrapped(|ui| {
                choose(ui, "Timecode position", &mut self.position, &Position::CHOICES);
                choose(ui, "Timecode size", &mut self.size, &Size::CHOICES);
                choose(ui, "Timecode foreground", &mut self.foreground, &Foreground::CHOICES);
                let label = ui.label(text("Timecode opacity (%)"));
                ui.add(egui::DragValue::new(&mut self.opacity_percent).range(0..=100)).labelled_by(label.id);
            });
        });
    }

    pub(super) fn draw(self, ui: &Ui, painter: &egui::Painter, picture: Rect, timecode: String) {
        if self.opacity_percent == 0 {
            return;
        }
        let size = self.size.points(picture.height());
        let margin = (size * 0.6).min(picture.width().min(picture.height()) * 0.15);
        let area = picture.shrink(margin);
        let opacity = f32::from(self.opacity_percent) / 100.0;
        let (ink, background) = self.foreground.colors();
        let ink = ink.gamma_multiply(opacity);
        let mut galley = painter.layout_no_wrap(timecode.clone(), mono(size), ink);
        let fit = (area.width() / galley.size().x).min(area.height() / galley.size().y).min(1.0);
        if fit < 1.0 {
            galley = painter.layout_no_wrap(timecode.clone(), mono(size * fit), ink);
        }
        let rect = self.position.align().align_size_within_rect(galley.size(), area);
        let backing = rect.expand2(vec2(6.0, 2.0)).intersect(picture);
        painter.rect_filled(backing, 2.0, background.gamma_multiply(opacity));
        painter.galley(rect.min, galley, ink);
        let label = crate::localized_format!("Timecode {value}", value = timecode);
        ui.interact(rect, ui.scope_id().with("video_timecode"), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
    }
}
