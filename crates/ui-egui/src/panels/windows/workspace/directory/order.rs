use super::super::column_views::Column;
use crate::localization::text;
use soundcraft_engine::io::probe_audio_file_properties;
use std::cmp::Ordering;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Order {
    primary: Rule,
    secondary: Rule,
}

impl Default for Order {
    fn default() -> Self {
        Self { primary: Rule { column: Some(Column::Name), descending: false }, secondary: Rule { column: None, descending: false } }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rule {
    column: Option<Column>,
    descending: bool,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct AudioColumns {
    duration_ns: Option<u128>,
    sample_rate: u32,
    channels: u16,
}

impl AudioColumns {
    pub(super) fn read(path: &Path) -> Option<Self> {
        let info = probe_audio_file_properties(path).ok()?;
        let sample_rate = info.sample_rate;
        let duration_ns = info.frames.filter(|_| sample_rate != 0).map(|frames| u128::from(frames) * 1_000_000_000 / u128::from(sample_rate));
        Some(Self { duration_ns, sample_rate, channels: info.channels })
    }

    pub(super) fn show(audio: Option<&Self>, ui: &mut egui::Ui) {
        let Some(audio) = audio else {
            ui.label(text("Audio metadata unavailable"));
            return;
        };
        let duration = audio.duration_ns.map(|ns| ns as f64 / 1_000_000_000.0);
        if let Some(seconds) = duration {
            ui.label(crate::localized_format!("{seconds:.3} s", seconds = seconds));
        }
        ui.label(crate::localized_format!("{} Hz", audio.sample_rate));
        ui.label(crate::localized_format!("{} ch", audio.channels));
    }

    pub(super) fn value_for(audio: Option<&Self>, column: Column) -> String {
        let value = audio.and_then(|audio| match column {
            Column::Name => None,
            Column::Duration => audio.duration_ns.map(|ns| {
                let seconds = ns as f64 / 1_000_000_000.0;
                crate::localized_format!("{seconds:.3} s", seconds = seconds)
            }),
            Column::SampleRate => Some(crate::localized_format!("{} Hz", audio.sample_rate)),
            Column::Channels => Some(crate::localized_format!("{} ch", audio.channels)),
        });
        value.unwrap_or_else(|| "—".into())
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Value {
    Name(String),
    Number(u128),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Key {
    descending: bool,
    value: Option<Value>,
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        // Missing fields sort after known ones regardless of direction.
        self.descending.cmp(&other.descending).then_with(|| match (&self.value, &other.value) {
            (Some(left), Some(right)) if self.descending => right.cmp(left),
            (Some(left), Some(right)) => left.cmp(right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        })
    }
}

impl Order {
    pub(super) fn needs_audio(self) -> bool {
        [self.primary, self.secondary].into_iter().any(|rule| rule.column.is_some_and(|column| column != Column::Name))
    }

    pub(super) fn entry(self, path: &Path, is_dir: bool, name: &str, read_metadata: bool) -> ([Key; 2], Option<AudioColumns>) {
        let audio = (!is_dir && read_metadata).then(|| AudioColumns::read(path)).flatten();
        let keys = [self.primary, self.secondary].map(|rule| rule.key(is_dir, name, audio.as_ref()));
        (keys, audio)
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui) {
        self.primary.control(ui, true);
        self.secondary.control(ui, false);
    }
}

impl Rule {
    fn key(self, is_dir: bool, name: &str, audio: Option<&AudioColumns>) -> Key {
        let value = if is_dir {
            None
        } else {
            match self.column {
                None => None,
                Some(Column::Name) => Some(Value::Name(name.into())),
                Some(Column::Duration) => audio.and_then(|info| info.duration_ns).map(Value::Number),
                Some(Column::SampleRate) => audio.map(|info| Value::Number(info.sample_rate.into())),
                Some(Column::Channels) => audio.map(|info| Value::Number(info.channels.into())),
            }
        };
        Key { descending: self.descending, value }
    }

    fn control(&mut self, ui: &mut egui::Ui, primary: bool) {
        ui.horizontal_wrapped(|ui| {
            let current = self.column.map_or_else(|| text("None"), Column::label);
            let label = text(if primary { "Primary Sort" } else { "Secondary Sort" });
            ui.label(label);
            egui::ComboBox::from_id_salt(primary)
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if !primary {
                        ui.selectable_value(&mut self.column, None, text("None"));
                    }
                    for column in Column::ALL {
                        ui.selectable_value(&mut self.column, Some(column), column.label());
                    }
                })
                .response
                .accessible_name(crate::localized_format!("{current}, {label}", current = current, label = label));
            let direction = text(if primary { "Primary Descending" } else { "Secondary Descending" });
            ui.add_enabled(self.column.is_some(), egui::Checkbox::new(&mut self.descending, direction));
        });
    }
}
