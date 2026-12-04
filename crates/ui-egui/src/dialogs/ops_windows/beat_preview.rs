use crate::{SoundApp, localization};
use serde_json::{Value, json};
use soundcraft_engine::cmd::{BeatTrigger, BeatTriggerCollection};
use soundcraft_model::{Session, SessionPosition, TrackId};
use soundcraft_time::{MAX_POSITION, Range, Samples};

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
    selection_tracks: Option<Vec<TrackId>>,
    cues: Vec<Cue>,
}

#[derive(Clone, Debug)]
struct Cue {
    sample: Samples,
    on_beat: bool,
    approved: bool,
    bar: i64,
    beat: i64,
    tracks: Option<Vec<TrackId>>,
}

impl BeatPreview {
    pub(super) fn new(document: u64, session: &Session, report: &Value) -> Option<Self> {
        let selection = session.edit.selection;
        let source = &report["source_meter"];
        let source_beats = source["numerator"].as_u64().zip(source["bars"].as_u64()).map(|(beats, bars)| beats * bars);
        let mut approved_beat = None;
        let cues = report["beats"]
            .as_array()?
            .iter()
            .filter_map(Value::as_i64)
            .map(|sample| {
                let on_beat = near_full_beat(session, selection, sample, source_beats);
                let (bar, beat) = nearest_project_beat(session, sample);
                let approved = on_beat && approved_beat != Some((bar, beat));
                if approved {
                    approved_beat = Some((bar, beat));
                }
                Cue { sample, on_beat, approved, bar, beat, tracks: None }
            })
            .collect();
        Some(Self { document, selection, selection_tracks: Some(session.edit.selected_tracks.clone()), cues })
    }

    pub(super) fn from_collection(document: u64, collection: BeatTriggerCollection) -> Self {
        let cues = collection
            .triggers
            .into_iter()
            .map(|trigger| {
                let BeatTrigger { sample, bar, beat, tracks } = trigger;
                Cue { sample, on_beat: true, approved: true, bar, beat, tracks: Some(tracks) }
            })
            .collect();
        Self { document, selection: collection.range, selection_tracks: None, cues }
    }

    pub(super) fn collection(&self) -> BeatTriggerCollection {
        let triggers = self
            .cues
            .iter()
            .filter(|cue| cue.approved)
            .map(|cue| BeatTrigger {
                sample: cue.sample,
                bar: cue.bar,
                beat: cue.beat,
                tracks: cue.tracks.as_ref().or(self.selection_tracks.as_ref()).cloned().unwrap_or_default(),
            })
            .collect();
        BeatTriggerCollection { range: self.selection, triggers }
    }

    pub(super) fn matches(&self, app: &SoundApp) -> bool {
        let edit = &app.engine.session().edit;
        app.ui.show_beat_detective
            && self.document == app.doc_epoch
            && self.selection_tracks.as_ref().is_none_or(|tracks| self.selection == edit.selection && *tracks == edit.selected_tracks)
    }
}

pub(crate) fn timeline_triggers(app: &SoundApp) -> impl Iterator<Item = (Samples, bool)> + '_ {
    let include_subdivisions = app.ops.beat_trigger_detail == TriggerDetail::Subdivisions;
    app.ops
        .beat_preview
        .as_ref()
        .filter(|preview| preview.matches(app))
        .into_iter()
        .flat_map(|preview| &preview.cues)
        .filter(move |cue| include_subdivisions || cue.on_beat)
        .map(|cue| (cue.sample, cue.on_beat))
}

fn nearest_project_beat(session: &Session, sample: Samples) -> (i64, i64) {
    let map = &session.tempo;
    let tick = map.samples_to_ticks(sample, session.sample_rate);
    let current = map.bar_beat_at_tick(tick);
    let period = map.meter_at_tick(tick).ticks_per_beat().max(1);
    let beat = if current.tick < period / 2 { current } else { map.bar_beat_at_tick(tick + period - current.tick) };
    (beat.bar.saturating_add(session.bar_number_offset()), beat.beat)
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
    if app.ops.beat_preview.as_ref().is_none_or(|preview| !preview.matches(app)) {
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
    crate::widgets::checkbox(ui, &mut app.ops.beat_edit_assignments, localization::text("Edit Trigger Assignments"));
    if app.ops.beat_edit_assignments {
        edit_assignments(app, ui);
    }
}

fn edit_assignments(app: &mut SoundApp, ui: &mut egui::Ui) {
    let Some(preview) = app.ops.beat_preview.as_mut() else { return };
    let row_height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical().max_height(150.0).id_salt("beat_trigger_assignments").show_rows(ui, row_height, preview.cues.len(), |ui, range| {
        for (index, cue) in preview.cues.iter_mut().enumerate().skip(range.start).take(range.len()) {
            assignment_row(ui, index + 1, cue);
        }
    });
    let n = preview.cues.iter().filter(|cue| cue.approved).count();
    crate::widgets::checkbox(ui, &mut app.ops.beat_preserve_samples, localization::text("Keep Selected Clips at Sample Positions"));
    if ui.add_enabled(n >= 2, egui::Button::new(localization::text("Generate Tempo Map"))).clicked() {
        let triggers = preview
            .cues
            .iter()
            .filter(|cue| cue.approved)
            .map(|cue| json!({"sample": cue.sample, "bar": cue.bar, "beat": cue.beat}))
            .collect::<Vec<_>>();
        let selection = preview.selection;
        let params = json!({"start": selection.start, "end": selection.end, "triggers": triggers, "preserve_samples": app.ops.beat_preserve_samples});
        app.ops.beat_map_status = match app.run("event.tempo_map_from_triggers", params) {
            Ok(report) => tempo_map_status(n, &report),
            Err(message) => localization::error_text(&message),
        };
    }
    if !app.ops.beat_map_status.is_empty() {
        ui.label(&app.ops.beat_map_status);
    }
}

fn tempo_map_status(count: usize, report: &Value) -> String {
    use localization::{Arg, format_positional};
    let mut status = format_positional("Tempo map generated from {} triggers", &[Arg::new(&count)]);
    let rounding = report["midi_rounding_samples"].as_u64().unwrap_or(0);
    if rounding > 0 {
        status.push('\n');
        status.push_str(&format_positional("MIDI tick rounding moved events by up to {} samples.", &[Arg::new(&rounding)]));
    }
    status
}

fn assignment_row(ui: &mut egui::Ui, index: usize, cue: &mut Cue) {
    use localization::{Arg, format_positional, text};
    ui.horizontal(|ui| {
        crate::widgets::checkbox(ui, &mut cue.approved, format_positional("Approve trigger {}", &[Arg::new(&index)]));
        ui.label(cue.sample.to_string());
        ui.label(text("Bar"));
        ui.add(egui::DragValue::new(&mut cue.bar).range(-MAX_POSITION..=MAX_POSITION))
            .accessible_name(format_positional("Trigger {} bar", &[Arg::new(&index)]));
        ui.label(text("Beat"));
        ui.add(egui::DragValue::new(&mut cue.beat).range(1..=64)).accessible_name(format_positional("Trigger {} beat", &[Arg::new(&index)]));
    });
}
