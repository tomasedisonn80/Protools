use crate::{SoundApp, localization};
use serde_json::Value;
use soundcraft_model::Session;
use soundcraft_time::{Range, Samples};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum TriggerDetail {
    Beats,
    #[default]
    Subdivisions,
}

impl TriggerDetail {
    const ALL: [Self; 2] = [Self::Beats, Self::Subdivisions];

    fn label(self) -> &'static str {
        match self {
            Self::Beats => "Beats Only",
            Self::Subdivisions => "Beats and Subdivisions",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct BeatPreview {
    document: u64,
    selection: Range,
    cues: Vec<(Samples, bool)>,
}

impl BeatPreview {
    pub(super) fn new(document: u64, session: &Session, report: &Value) -> Option<Self> {
        let selection = session.edit.selection;
        let source = &report["source_meter"];
        let source_beats = source["numerator"].as_u64().zip(source["bars"].as_u64()).map(|(beats, bars)| beats * bars);
        let cues = report["beats"]
            .as_array()?
            .iter()
            .filter_map(Value::as_i64)
            .map(|sample| (sample, near_full_beat(session, selection, sample, source_beats)))
            .collect();
        Some(Self { document, selection, cues })
    }
}

pub(crate) fn timeline_triggers(app: &SoundApp) -> impl Iterator<Item = (Samples, bool)> + '_ {
    let include_subdivisions = app.ops.beat_trigger_detail == TriggerDetail::Subdivisions;
    app.ops
        .beat_preview
        .as_ref()
        .filter(|preview| app.ui.show_beat_detective && preview.document == app.doc_epoch && preview.selection == app.engine.session().edit.selection)
        .into_iter()
        .flat_map(|preview| preview.cues.iter().copied())
        .filter(move |&(_, on_beat)| include_subdivisions || on_beat)
}

fn near_full_beat(session: &Session, selection: Range, sample: Samples, source_beats: Option<u64>) -> bool {
    let (elapsed, period) = if let Some(source_beats) = source_beats {
        ((sample - selection.start) as f64 * source_beats as f64, selection.len().max(1) as f64)
    } else {
        let tick = session.tempo.samples_to_ticks(sample, session.sample_rate);
        let beat = session.tempo.bar_beat_at_tick(tick);
        (beat.tick as f64, session.tempo.meter_at_tick(tick).ticks_per_beat().max(1) as f64)
    };
    let phase = (elapsed / period).rem_euclid(1.0);
    // Preserve timing variations around a beat without grouping in the shortest common offbeats.
    phase.min(1.0 - phase) <= 1.0 / 6.0
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    if app.ops.beat_preview.is_none() {
        return;
    }
    egui::ComboBox::new("beat_trigger_detail", localization::text("Timeline Trigger Detail"))
        .selected_text(localization::text(app.ops.beat_trigger_detail.label()))
        .show_ui(ui, |ui| {
            for detail in TriggerDetail::ALL {
                ui.selectable_value(&mut app.ops.beat_trigger_detail, detail, localization::text(detail.label()));
            }
        });
    let visible = timeline_triggers(app).count();
    ui.label(localization::format_positional("Timeline triggers: {}", &[localization::Arg::new(&visible)]));
}
