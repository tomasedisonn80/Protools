//! Event-menu operation windows: Beat Analysis, Tempo Operations, Time Operations, MIDI
//! Operations and MIDI Real-Time Properties. Each is a small form over engine commands.

use crate::SoundApp;
use crate::theme::Tokens;
use egui::vec2;
use serde_json::{Value, json};
use soundcraft_engine::cmd::{GrooveSettings, MAX_GROOVE_COMMENT, MidiChordTrigger, groove_infos};
use soundcraft_engine::io::TransientBand;

mod beat_collections;
mod beat_gap_fill;
mod beat_preview;

pub(crate) use beat_preview::timeline_triggers;
use beat_preview::{BeatPreview, TriggerDetail};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OpsState {
    pub beat_sensitivity: f32,
    pub beat_frequency_band: TransientBand,
    pub beat_use_source_meter: bool,
    pub beat_source_numerator: u32,
    pub beat_source_denominator: u32,
    pub beat_source_bars: u32,
    pub beat_midi_chord_trigger: MidiChordTrigger,
    pub beat_separate: bool,
    pub beat_pre_hit_ms: f64,
    pub beat_set_tempo: bool,
    pub beat_result: String,
    #[serde(skip)]
    beat_gap_fill: beat_gap_fill::Options,
    beat_trigger_detail: TriggerDetail,
    #[serde(skip)]
    beat_preview: Option<BeatPreview>,
    #[serde(skip)]
    beat_edit_assignments: bool,
    #[serde(skip)]
    beat_map_status: String,
    #[serde(skip)]
    beat_collections: beat_collections::CollectionForm,
    beat_preserve_samples: bool,
    pub tempo_curve: String,
    pub tempo_start: f64,
    pub tempo_end: f64,
    pub time_op: String,
    pub time_seconds: f64,
    pub meter_num: u32,
    pub meter_den: u32,
    pub midi_op: String,
    pub quant_grid: String,
    #[serde(skip)]
    groove_name: String,
    #[serde(skip)]
    groove_selected: String,
    #[serde(skip)]
    groove_result: Option<Result<String, String>>,
    #[serde(skip)]
    groove_comment: String,
    #[serde(skip)]
    groove_duration_strength: f64,
    #[serde(skip)]
    groove_velocity_strength: f64,
    #[serde(skip)]
    groove_recall: bool,
    groove_audio_attacks: bool,
    #[serde(skip)]
    groove_recalled: Option<(String, GrooveSettings)>,
    pub quant_origin_ticks: i64,
    pub quantize_releases: bool,
    pub quantize_audio_starts: bool,
    pub quant_strength: f64,
    pub quant_swing: f64,
    pub quant_include_within: u8,
    pub quant_exclude_within: u8,
    pub quant_random: u8,
    pub transpose: i64,
    pub transpose_by_degrees: bool,
    pub transpose_degrees: i64,
    pub velocity_add: i64,
    pub velocity_scale: u16,
    pub velocity_random: u8,
    pub velocity_ramp_from: u8,
    pub velocity_ramp_to: u8,
    pub velocity_min: u8,
    pub velocity_max: u8,
    pub release_velocity_add: i64,
    pub step_duration_ticks: i64,
    pub step_tuplet_notes: u8,
    pub step_tuplet_in_time_of: u8,
    pub step_gate_percent: u8,
    #[serde(skip)]
    rtp_clip_scope: bool,
    pub rtp_velocity: i64,
    pub rtp_transpose: i64,
    pub rtp_duration: f64,
    pub rtp_delay: i64,
    pub rtp_delay_ms: f64,
    pub rtp_delay_in_ms: bool,
    pub rtp_quantize: bool,
    pub rtp_quantize_grid: i64,
    /// The MIDI tracks the Real-Time Properties form was last filled from, and the values it read:
    /// the form re-reads the tracks when either changes (#444).
    pub rtp_targets: Vec<soundcraft_model::TrackId>,
    pub rtp_loaded: Option<RtpValues>,
    pub rtp_loaded_ms: Option<f64>,
    pub rtp_loaded_quantize: Option<(bool, i64)>,
    pub identify_bars: u32,
}

impl Default for OpsState {
    fn default() -> Self {
        OpsState {
            beat_sensitivity: 0.5,
            beat_frequency_band: TransientBand::default(),
            beat_use_source_meter: false,
            beat_source_numerator: 4,
            beat_source_denominator: 4,
            beat_source_bars: 1,
            beat_midi_chord_trigger: MidiChordTrigger::default(),
            beat_separate: true,
            beat_pre_hit_ms: 0.0,
            beat_set_tempo: false,
            beat_result: String::new(),
            beat_gap_fill: Default::default(),
            beat_trigger_detail: TriggerDetail::default(),
            beat_preview: None,
            beat_edit_assignments: false,
            beat_map_status: String::new(),
            beat_collections: beat_collections::CollectionForm::default(),
            beat_preserve_samples: false,
            tempo_curve: "linear".into(),
            tempo_start: 100.0,
            tempo_end: 120.0,
            time_op: "insert".into(),
            time_seconds: 4.0,
            meter_num: 4,
            meter_den: 4,
            midi_op: "quantize".into(),
            quant_grid: "1/16".into(),
            groove_name: String::new(),
            groove_selected: String::new(),
            groove_result: None,
            groove_comment: String::new(),
            groove_duration_strength: 0.0,
            groove_velocity_strength: 0.0,
            groove_recall: false,
            groove_audio_attacks: false,
            groove_recalled: None,
            quant_origin_ticks: 0,
            quantize_releases: false,
            quantize_audio_starts: false,
            quant_strength: 100.0,
            quant_swing: 0.0,
            quant_include_within: 100,
            quant_exclude_within: 0,
            quant_random: 0,
            transpose: 12,
            transpose_by_degrees: false,
            transpose_degrees: 1,
            velocity_add: 10,
            velocity_scale: 100,
            velocity_random: 0,
            velocity_ramp_from: 30,
            velocity_ramp_to: 90,
            velocity_min: 1,
            velocity_max: 127,
            release_velocity_add: 10,
            step_duration_ticks: soundcraft_time::TICKS_PER_QUARTER / 2,
            step_tuplet_notes: 1,
            step_tuplet_in_time_of: 1,
            step_gate_percent: 100,
            rtp_clip_scope: false,
            rtp_velocity: 0,
            rtp_transpose: 0,
            rtp_duration: 100.0,
            rtp_delay: 0,
            rtp_delay_ms: 0.0,
            rtp_delay_in_ms: false,
            rtp_quantize: false,
            rtp_quantize_grid: soundcraft_time::TICKS_PER_QUARTER / 4,
            rtp_targets: Vec::new(),
            rtp_loaded: None,
            rtp_loaded_ms: None,
            rtp_loaded_quantize: None,
            identify_bars: 1,
        }
    }
}

fn result_line(ui: &mut egui::Ui, r: &Result<Value, String>) {
    match r {
        Ok(v) => {
            let s = v.to_string();
            ui.label(egui::RichText::new(if s.len() > 160 { format!("{}…", &s[..160]) } else { s }).small().color(Tokens::current().counter_text));
        }
        Err(e) => {
            ui.label(egui::RichText::new(e).small().color(Tokens::current().rec));
        }
    }
}

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    beat_detective(app, ctx);
    tempo_ops(app, ctx);
    time_ops(app, ctx);
    midi_ops(app, ctx);
    rtp(app, ctx);
}

/// Beat Analysis window: sensitivity, separate and set-tempo options, Analyze and Apply results, and Identify Beat.
fn beat_detective(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_beat_detective;
    if !open {
        return;
    }
    egui::Window::new(crate::localization::text("Beat Analysis"))
        .id(egui::Id::unique("Beat Analysis"))
        .open(&mut open)
        .default_size(vec2(360.0, 220.0))
        .show(ctx, |ui| {
            ui.label(crate::localization::text("Analyses the edit selection on the selected tracks."));
            ui.add(egui::Slider::new(&mut app.ops.beat_sensitivity, 0.0..=1.0).text(crate::localization::text("Sensitivity")));
            egui::ComboBox::new("beat_frequency_band", crate::localization::text("Frequency Emphasis"))
                .selected_text(crate::localization::text(app.ops.beat_frequency_band.label()))
                .show_ui(ui, |ui| {
                    for band in TransientBand::ALL {
                        ui.selectable_value(&mut app.ops.beat_frequency_band, band, crate::localization::text(band.label()));
                    }
                });
            egui::ComboBox::new("beat_midi_chord_trigger", crate::localization::text("MIDI Chord Trigger"))
                .selected_text(crate::localization::text(app.ops.beat_midi_chord_trigger.label()))
                .show_ui(ui, |ui| {
                    for trigger in MidiChordTrigger::ALL {
                        ui.selectable_value(&mut app.ops.beat_midi_chord_trigger, trigger, crate::localization::text(trigger.label()));
                    }
                });
            beat_source_controls(ui, &mut app.ops);
            crate::widgets::checkbox(ui, &mut app.ops.beat_separate, crate::localization::text("Separate clips at detected beats"));
            if app.ops.beat_separate {
                ui.horizontal(|ui| {
                    let label = crate::localization::text("Pre-hit Padding (ms)");
                    ui.label(label);
                    ui.add(egui::DragValue::new(&mut app.ops.beat_pre_hit_ms).range(0.0..=1000.0).max_decimals(2)).accessible_name(label);
                });
            }
            crate::widgets::checkbox(ui, &mut app.ops.beat_set_tempo, crate::localization::text("Set the session tempo from the beats"));
            ui.horizontal(|ui| {
                if ui.button(crate::localization::text("Analyze")).clicked() {
                    analyze_beats(app, false, false);
                }
                if ui.button(egui::RichText::new(crate::localization::text("Apply")).strong()).clicked() {
                    analyze_beats(app, app.ops.beat_separate, app.ops.beat_set_tempo);
                }
            });
            beat_preview::show(app, ui);
            beat_collections::show(app, ui);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(crate::localization::text("Identify Beat: selection is"));
                ui.add(egui::DragValue::new(&mut app.ops.identify_bars).range(1..=64))
                    .accessible_name(crate::localization::text("Identify beat bars"));
                ui.label(crate::localization::text("bar(s)"));
                if ui.button(crate::localization::text("Set Tempo")).clicked() {
                    let r = app.run("event.identify_beat", json!({"bars": app.ops.identify_bars}));
                    app.ops.beat_result = r.map_or_else(|e| e, |v| v.to_string());
                }
            });
            if !app.ops.beat_result.is_empty() {
                ui.label(egui::RichText::new(beat_analysis_summary(&app.ops.beat_result)).small());
            }
            beat_gap_fill::show(app, ui);
        });
    app.ui.show_beat_detective = open;
}

fn beat_source_controls(ui: &mut egui::Ui, ops: &mut OpsState) {
    use crate::localization::text;
    crate::widgets::checkbox(ui, &mut ops.beat_use_source_meter, text("Describe Selection in Source Bars"));
    if ops.beat_use_source_meter {
        ui.horizontal(|ui| {
            ui.label(text("Source Meter"));
            ui.add(egui::DragValue::new(&mut ops.beat_source_numerator).range(1..=64)).accessible_name(text("Source meter numerator"));
            ui.label("/");
            egui::ComboBox::new("beat_source_denominator", text("Source meter denominator"))
                .selected_text(ops.beat_source_denominator.to_string())
                .show_ui(ui, |ui| {
                    for denominator in [1, 2, 4, 8, 16, 32, 64] {
                        ui.selectable_value(&mut ops.beat_source_denominator, denominator, denominator.to_string());
                    }
                });
            ui.label(text("Source Bars"));
            ui.add(egui::DragValue::new(&mut ops.beat_source_bars).range(1..=256)).accessible_name(text("Source Bars"));
        });
    }
}

fn beat_analysis_summary(result: &str) -> String {
    use crate::localization::{Arg, format_positional};
    let report = serde_json::from_str::<Value>(result).ok();
    if let Some(source) = report.as_ref().and_then(|report| report.get("source_meter")) {
        return format_positional(
            "{} bars of {}/{} · {} BPM",
            &[Arg::new(&source["bars"]), Arg::new(&source["numerator"]), Arg::new(&source["denominator"]), Arg::new(&source["bpm"])],
        );
    }
    if result.len() > 300 { format!("{}…", &result[..result.floor_char_boundary(300)]) } else { result.to_owned() }
}

fn analyze_beats(app: &mut SoundApp, separate: bool, set_tempo: bool) {
    let source_meter = app.ops.beat_use_source_meter.then(|| {
        json!({
            "numerator": app.ops.beat_source_numerator,
            "denominator": app.ops.beat_source_denominator,
            "bars": app.ops.beat_source_bars,
        })
    });
    let result = app.run(
        "event.beat_detective",
        json!({
            "sensitivity": app.ops.beat_sensitivity,
            "frequency_band": app.ops.beat_frequency_band,
            "source_meter": source_meter,
            "midi_chord_trigger": app.ops.beat_midi_chord_trigger,
            "separate": separate,
            "pre_hit_ms": app.ops.beat_pre_hit_ms,
            "set_tempo": set_tempo,
        }),
    );
    app.ops.beat_map_status.clear();
    app.ops.beat_preview = result.as_ref().ok().and_then(|report| BeatPreview::new(app.doc_epoch, app.engine.session(), report));
    app.ops.beat_result = result.map_or_else(|error| error, |value| value.to_string());
}

/// Command the Tempo Operations Apply button sends. Stretch uses `factor = start / end`
/// so a lower end BPM lengthens the selection (`event.tempo_stretch` has no `end_bpm`).
pub(crate) fn tempo_ops_apply(curve: &str, start_bpm: f64, end_bpm: f64) -> (&'static str, Value) {
    let start = if start_bpm.is_finite() { start_bpm.max(1.0) } else { 1.0 };
    let end = if end_bpm.is_finite() { end_bpm.max(1.0) } else { 1.0 };
    match curve {
        "constant" => ("event.tempo_constant", json!({"bpm": start_bpm})),
        "parabolic" => ("event.tempo_parabolic", json!({"start_bpm": start_bpm, "end_bpm": end_bpm})),
        "s-curve" => ("event.tempo_s_curve", json!({"start_bpm": start_bpm, "end_bpm": end_bpm})),
        "scale" => ("event.tempo_scale", json!({"factor": end / start})),
        "stretch" => ("event.tempo_stretch", json!({"factor": start / end})),
        _ => ("event.tempo_linear", json!({"start_bpm": start_bpm, "end_bpm": end_bpm})),
    }
}

/// Tempo Operations window: choose a curve and start/end tempo, then dispatch its command using the edit selection.
/// Constant sends only the start BPM; without a nonempty range, its command defaults to sample zero.
fn tempo_ops(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_tempo_ops;
    if !open {
        return;
    }
    egui::Window::new(crate::localization::text("Tempo Operations"))
        .id(egui::Id::unique("Tempo Operations"))
        .open(&mut open)
        .default_size(vec2(360.0, 200.0))
        .show(ctx, |ui| {
            egui::ComboBox::from_label(crate::localization::text("Curve")).selected_text(crate::localization::text(&app.ops.tempo_curve)).show_ui(
                ui,
                |ui| {
                    for c in ["constant", "linear", "parabolic", "s-curve", "scale", "stretch"] {
                        ui.selectable_value(&mut app.ops.tempo_curve, c.to_string(), crate::localization::text(c));
                    }
                },
            );
            ui.add(egui::DragValue::new(&mut app.ops.tempo_start).range(5.0..=999.0).prefix(crate::localization::text("start bpm ")))
                .accessible_name(crate::localization::text("Start tempo (BPM)"));
            ui.add(egui::DragValue::new(&mut app.ops.tempo_end).range(5.0..=999.0).prefix(crate::localization::text("end bpm ")))
                .accessible_name(crate::localization::text("End tempo (BPM)"));
            ui.label(
            egui::RichText::new(crate::localization::text(
                "Applies across the edit selection (constant: at the insertion point; scale: factor = end / start; stretch: factor = start / end).",
            ))
            .small(),
        );
            if ui.button(egui::RichText::new(crate::localization::text("Apply")).strong()).clicked() {
                let (id, p) = tempo_ops_apply(&app.ops.tempo_curve, app.ops.tempo_start, app.ops.tempo_end);
                let r = app.run(id, p);
                result_line(ui, &r);
            }
        });
    app.ui.show_tempo_ops = open;
}

/// Time Operations window: insert a duration in seconds at the selection start, cut the edit selection, change the
/// meter, or move the song start to the selection start.
fn time_ops(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_time_ops;
    if !open {
        return;
    }
    egui::Window::new(crate::localization::text("Time Operations"))
        .id(egui::Id::unique("Time Operations"))
        .open(&mut open)
        .default_size(vec2(360.0, 200.0))
        .show(ctx, |ui| {
            egui::ComboBox::from_label(crate::localization::text("Operation")).selected_text(crate::localization::text(&app.ops.time_op)).show_ui(
                ui,
                |ui| {
                    for c in ["insert", "cut", "change meter", "move song start"] {
                        ui.selectable_value(&mut app.ops.time_op, c.to_string(), crate::localization::text(c));
                    }
                },
            );
            match app.ops.time_op.as_str() {
                "change meter" => {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut app.ops.meter_num).range(1..=64))
                            .accessible_name(crate::localization::text("Meter numerator"));
                        ui.label(crate::localization::text("/"));
                        let den = egui::ComboBox::from_id_salt("den").selected_text(app.ops.meter_den.to_string()).show_ui(ui, |ui| {
                            for d in [2u32, 4, 8, 16] {
                                ui.selectable_value(&mut app.ops.meter_den, d, d.to_string());
                            }
                        });
                        den.response.accessible_name(crate::localization::text("Meter denominator"));
                    });
                }
                "insert" => {
                    ui.add(egui::DragValue::new(&mut app.ops.time_seconds).range(0.0..=3600.0).suffix(" s"))
                        .accessible_name(crate::localization::text("Time (seconds)"));
                }
                _ => {
                    ui.label(egui::RichText::new(crate::localization::text("Uses the edit selection.")).small());
                }
            }
            if ui.button(egui::RichText::new(crate::localization::text("Apply")).strong()).clicked() {
                let at = app.engine.session().edit.selection.start;
                let r = match app.ops.time_op.as_str() {
                    "insert" => app.run("event.insert_time", json!({"start": at, "length": {"seconds": app.ops.time_seconds}})),
                    "cut" => app.run("event.cut_time", json!({})),
                    "change meter" => app.run("event.meter", json!({"numerator": app.ops.meter_num, "denominator": app.ops.meter_den, "at": at})),
                    _ => app.run("event.move_song_start", json!({"to": at})),
                };
                result_line(ui, &r);
            }
        });
    app.ui.show_time_ops = open;
}

fn midi_ops(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_midi_ops;
    if !open {
        return;
    }
    egui::Window::new(crate::localization::text("MIDI Operations"))
        .id(egui::Id::unique("MIDI Operations"))
        .open(&mut open)
        .default_size(vec2(360.0, 220.0))
        .show(ctx, |ui| {
            egui::ComboBox::from_label(crate::localization::text("Operation")).selected_text(crate::localization::text(&app.ops.midi_op)).show_ui(
                ui,
                |ui| {
                    for c in [
                        "quantize",
                        "groove quantize",
                        "transpose",
                        "change velocity",
                        "velocity ramp",
                        "change release velocity",
                        "flatten performance",
                        "restore performance",
                    ] {
                        ui.selectable_value(&mut app.ops.midi_op, c.to_string(), crate::localization::text(c));
                    }
                },
            );
            if app.ops.midi_op == "groove quantize" {
                groove_quantize(app, ui);
                return;
            }
            match app.ops.midi_op.as_str() {
                "quantize" => {
                    choose_quantize_grid(ui, &mut app.ops.quant_grid);
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut app.ops.quantize_releases, false, crate::localization::text("Note attacks"));
                        ui.radio_value(&mut app.ops.quantize_releases, true, crate::localization::text("Note releases"));
                    });
                    ui.add_enabled(
                        !app.ops.quantize_releases,
                        egui::Checkbox::new(&mut app.ops.quantize_audio_starts, crate::localization::text("Include audio clip starts")),
                    );
                    ui.add(egui::Slider::new(&mut app.ops.quant_strength, 0.0..=100.0).text(crate::localization::text("Strength %")));
                    ui.add(egui::Slider::new(&mut app.ops.quant_swing, 0.0..=100.0).text(crate::localization::text("Swing %")));
                    for (label, field) in [
                        ("Grid offset (ticks)", egui::DragValue::new(&mut app.ops.quant_origin_ticks)),
                        ("Include within (% of half grid)", egui::DragValue::new(&mut app.ops.quant_include_within).range(0..=100)),
                        ("Exclude within (% of half grid)", egui::DragValue::new(&mut app.ops.quant_exclude_within).range(0..=100)),
                        ("Randomize timing (% of half grid)", egui::DragValue::new(&mut app.ops.quant_random).range(0..=100)),
                    ] {
                        ui.horizontal(|ui| {
                            let label = ui.label(crate::localization::text(label));
                            ui.add(field).labelled_by(label.id);
                        });
                    }
                }
                "transpose" => {
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut app.ops.transpose_by_degrees, false, crate::localization::text("Semitones"));
                        ui.radio_value(&mut app.ops.transpose_by_degrees, true, crate::localization::text("Scale degrees"));
                    });
                    if app.ops.transpose_by_degrees {
                        let label = ui.label(crate::localization::text("Scale degree shift"));
                        ui.add(egui::DragValue::new(&mut app.ops.transpose_degrees).range(-28..=28)).labelled_by(label.id);
                    } else {
                        ui.add(egui::Slider::new(&mut app.ops.transpose, -48..=48).text(crate::localization::text("Semitones")));
                    }
                }
                "change velocity" => {
                    for (label, field) in [
                        ("Velocity scale (%)", egui::DragValue::new(&mut app.ops.velocity_scale).range(0..=1000)),
                        ("Velocity offset", egui::DragValue::new(&mut app.ops.velocity_add).range(-127..=127)),
                        ("Velocity randomization (±)", egui::DragValue::new(&mut app.ops.velocity_random).range(0..=127)),
                        ("Minimum velocity", egui::DragValue::new(&mut app.ops.velocity_min).range(1..=127)),
                        ("Maximum velocity", egui::DragValue::new(&mut app.ops.velocity_max).range(1..=127)),
                    ] {
                        ui.horizontal(|ui| {
                            let label = ui.label(crate::localization::text(label));
                            ui.add(field).labelled_by(label.id);
                        });
                    }
                }
                "velocity ramp" => {
                    for (label, value) in [("Start velocity", &mut app.ops.velocity_ramp_from), ("End velocity", &mut app.ops.velocity_ramp_to)] {
                        ui.horizontal(|ui| {
                            let label = ui.label(crate::localization::text(label));
                            ui.add(egui::DragValue::new(value).range(1..=127)).labelled_by(label.id);
                        });
                    }
                }
                "change release velocity" => {
                    ui.add(
                        egui::Slider::new(&mut app.ops.release_velocity_add, -127..=127).text(crate::localization::text("Release velocity offset")),
                    );
                }
                _ => {}
            }
            let supports_notes = matches!(app.ops.midi_op.as_str(), "change velocity" | "velocity ramp")
                || (app.ops.midi_op == "transpose" && app.ops.transpose_by_degrees);
            let mixed_quantize = app.ops.midi_op == "quantize" && app.ops.quantize_audio_starts && !app.ops.quantize_releases;
            let selected_notes = (supports_notes || mixed_quantize) && app.ui.show_midi_editor && !app.midi.selected.is_empty();
            let target = if mixed_quantize && selected_notes {
                "Applies to the selected piano roll notes and audio clips."
            } else if mixed_quantize {
                "Applies to audio clip starts and MIDI notes in the edit selection."
            } else if selected_notes {
                "Applies to the selected piano roll notes."
            } else {
                "Applies to the selected MIDI clips (or those under the selection)."
            };
            ui.label(egui::RichText::new(crate::localization::text(target)).small());
            if ui.button(egui::RichText::new(crate::localization::text("Apply")).strong()).clicked() {
                let r = match app.ops.midi_op.as_str() {
                    "quantize" => {
                        let params = json!({
                            "grid": app.ops.quant_grid,
                            "strength": app.ops.quant_strength,
                            "swing": app.ops.quant_swing,
                            "origin_ticks": app.ops.quant_origin_ticks,
                            "target": if app.ops.quantize_releases { "releases" } else { "starts" },
                            "include_within": app.ops.quant_include_within,
                            "exclude_within": app.ops.quant_exclude_within,
                            "random": app.ops.quant_random,
                            "include_audio": mixed_quantize,
                        });
                        if mixed_quantize && selected_notes {
                            crate::midi_editor::apply_selected_note_edit(app, "event.quantize", params)
                        } else {
                            app.run("event.quantize", params)
                        }
                    }
                    "transpose" if app.ops.transpose_by_degrees => {
                        let params = json!({"degrees": app.ops.transpose_degrees});
                        if selected_notes {
                            crate::midi_editor::apply_selected_note_edit(app, "event.transpose", params)
                        } else {
                            app.run("event.transpose", params)
                        }
                    }
                    "transpose" => app.run("event.transpose", json!({"semitones": app.ops.transpose})),
                    "change velocity" | "velocity ramp" => {
                        let params = if app.ops.midi_op == "velocity ramp" {
                            json!({"ramp":{"from": app.ops.velocity_ramp_from, "to": app.ops.velocity_ramp_to}})
                        } else {
                            json!({
                                "scale": f32::from(app.ops.velocity_scale) / 100.0,
                                "add": app.ops.velocity_add,
                                "humanize": app.ops.velocity_random,
                                "min": app.ops.velocity_min,
                                "max": app.ops.velocity_max,
                            })
                        };
                        if selected_notes {
                            crate::midi_editor::apply_selected_note_edit(app, "event.change_velocity", params)
                        } else {
                            app.run("event.change_velocity", params)
                        }
                    }
                    "change release velocity" => app.run("event.change_velocity", json!({"release_add": app.ops.release_velocity_add})),
                    "flatten performance" => app.run("event.flatten_performance", json!({})),
                    _ => app.run("event.restore_performance", json!({})),
                };
                result_line(ui, &r);
            }
        });
    app.ui.show_midi_ops = open;
}

fn choose_quantize_grid(ui: &mut egui::Ui, grid: &mut String) {
    egui::ComboBox::from_label(crate::localization::text("Grid")).selected_text(grid.as_str()).show_ui(ui, |ui| {
        for g in ["1/1", "1/2", "1/4", "1/8", "1/8t", "1/16", "1/16t", "1/32"] {
            ui.selectable_value(grid, g.to_owned(), g);
        }
    });
}

fn groove_quantize(app: &mut SoundApp, ui: &mut egui::Ui) {
    let grooves = groove_infos(app.engine.session());
    if !grooves.contains_key(&app.ops.groove_selected) {
        app.ops.groove_selected = grooves.keys().next().cloned().unwrap_or_default();
    }
    ui.add_enabled_ui(!grooves.is_empty(), |ui| {
        let selected_text = if app.ops.groove_selected.is_empty() { crate::localization::text("No saved grooves") } else { &app.ops.groove_selected };
        egui::ComboBox::from_label(crate::localization::text("Saved groove")).selected_text(selected_text).show_ui(ui, |ui| {
            for name in grooves.keys() {
                ui.selectable_value(&mut app.ops.groove_selected, name.clone(), name);
            }
        });
    });
    ui.checkbox(&mut app.ops.groove_recall, crate::localization::text("Recall saved groove settings"));
    ui.checkbox(&mut app.ops.groove_audio_attacks, crate::localization::text("Apply to audio clip attacks"));
    let selected = grooves.get(&app.ops.groove_selected);
    if let Some(info) = selected.filter(|info| !info.comment.is_empty()) {
        ui.label(&info.comment);
    }
    let settings_to_recall = selected.filter(|_| app.ops.groove_recall).map(|info| (app.ops.groove_selected.clone(), info.settings));
    if settings_to_recall != app.ops.groove_recalled {
        if let Some((_, settings)) = &settings_to_recall {
            app.ops.quant_strength = settings.strength;
            app.ops.groove_duration_strength = settings.duration_strength;
            app.ops.groove_velocity_strength = settings.velocity_strength;
        }
        app.ops.groove_recalled = settings_to_recall;
    }
    for (label, slider) in [
        ("Strength %", &mut app.ops.quant_strength),
        ("Groove duration %", &mut app.ops.groove_duration_strength),
        ("Groove velocity %", &mut app.ops.groove_velocity_strength),
    ] {
        ui.add(egui::Slider::new(slider, 0.0..=100.0).text(crate::localization::text(label)));
    }
    let params = json!({
        "strength": app.ops.quant_strength, "duration_strength": app.ops.groove_duration_strength, "velocity_strength": app.ops.groove_velocity_strength,
    });
    let selected_notes = app.ui.show_midi_editor && !app.midi.selected.is_empty();
    let target = if app.ops.groove_audio_attacks {
        "Applies to audio clip sync points or starts."
    } else if selected_notes {
        "Applies to the selected piano roll notes."
    } else {
        "Applies to the selected MIDI clips (or those under the selection)."
    };
    ui.label(egui::RichText::new(crate::localization::text(target)).small());
    if ui.add_enabled(selected.is_some(), egui::Button::new(crate::localization::text("Apply Groove"))).clicked() {
        let mut args = params.clone();
        args["name"] = json!(app.ops.groove_selected);
        let result = if app.ops.groove_audio_attacks {
            app.run("clip.quantize_to_groove", args)
        } else if selected_notes {
            crate::midi_editor::apply_selected_note_edit(app, "event.groove_quantize", args)
        } else {
            app.run("event.groove_quantize", args)
        };
        let name = &app.ops.groove_selected;
        app.ops.groove_result = Some(result.map(|_| crate::localized_format!("Applied groove {name}", name = name)));
    }

    ui.separator();
    choose_quantize_grid(ui, &mut app.ops.quant_grid);
    let label = ui.label(crate::localization::text("New groove name"));
    ui.add(egui::TextEdit::singleline(&mut app.ops.groove_name).char_limit(80)).labelled_by(label.id);
    let label = ui.label(crate::localization::text("New groove comment"));
    ui.add(egui::TextEdit::multiline(&mut app.ops.groove_comment).desired_rows(2).char_limit(MAX_GROOVE_COMMENT)).labelled_by(label.id);
    if ui.button(crate::localization::text("Save Groove from Selected Clip")).clicked() {
        let name = app.ops.groove_name.trim().to_owned();
        let mut args = params;
        args["name"] = json!(name);
        args["grid"] = json!(app.ops.quant_grid);
        args["comment"] = json!(app.ops.groove_comment);
        let result = app.run("event.groove_extract", args);
        if result.is_ok() {
            app.ops.groove_selected = name.clone();
            app.ops.groove_name.clear();
            app.ops.groove_comment.clear();
        }
        app.ops.groove_result = Some(result.map(|_| crate::localized_format!("Saved groove {name}", name = name)));
    }
    if let Some(result) = &app.ops.groove_result {
        let (message, color) = match result {
            Ok(message) => (message, Tokens::current().counter_text),
            Err(error) => (error, Tokens::current().rec),
        };
        ui.colored_label(color, message.as_str());
    }
}

const CLIP_RTP_GESTURE: &str = "clip.midi_rtp";

fn rtp(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_rtp;
    if !open {
        end_clip_rtp_gesture(app, ctx);
        return;
    }
    let targets = app.engine.target_tracks();
    sync_rtp_form(&mut app.ops, app.engine.session(), targets, ctx.dragged_id().is_some());
    egui::Window::new(crate::localization::text("MIDI Real-Time Properties"))
        .id(egui::Id::unique("MIDI Real-Time Properties"))
        .open(&mut open)
        .default_size(vec2(340.0, 200.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut app.ops.rtp_clip_scope, false, crate::localization::text("MIDI tracks"));
                ui.radio_value(&mut app.ops.rtp_clip_scope, true, crate::localization::text("Selected MIDI clips"));
            });
            if app.ops.rtp_clip_scope {
                clip_rtp_form(app, ui);
                return;
            }
            ui.label(crate::localization::text("Non-destructive, applied at playback to the selected MIDI tracks."));
            let mut changed = RtpChanged::default();
            changed.velocity =
                ui.add(egui::Slider::new(&mut app.ops.rtp_velocity, -127..=127).text(crate::localization::text("Velocity +"))).changed();
            changed.transpose =
                ui.add(egui::Slider::new(&mut app.ops.rtp_transpose, -48..=48).text(crate::localization::text("Transpose"))).changed();
            changed.duration =
                ui.add(egui::Slider::new(&mut app.ops.rtp_duration, 1.0..=400.0).text(crate::localization::text("Duration %"))).changed();
            let was_ms = app.ops.rtp_delay_in_ms;
            ui.horizontal(|ui| {
                ui.radio_value(&mut app.ops.rtp_delay_in_ms, false, crate::localization::text("Tick delay"));
                ui.radio_value(&mut app.ops.rtp_delay_in_ms, true, crate::localization::text("Millisecond delay"));
            });
            let value_changed = if app.ops.rtp_delay_in_ms {
                let limit = soundcraft_mix::MIDI_RTP_MAX_DELAY_MS;
                ui.horizontal(|ui| {
                    let label = ui.label(crate::localization::text("Delay (ms)"));
                    ui.add(egui::DragValue::new(&mut app.ops.rtp_delay_ms).range(-limit..=limit).speed(0.1)).labelled_by(label.id).changed()
                })
                .inner
            } else {
                ui.add(egui::Slider::new(&mut app.ops.rtp_delay, -960..=960).text(crate::localization::text("Delay (ticks)"))).changed()
            };
            changed.delay = was_ms != app.ops.rtp_delay_in_ms || value_changed;
            changed.quantize = ui.checkbox(&mut app.ops.rtp_quantize, crate::localization::text("Playback quantize")).changed();
            changed.quantize_grid = ui
                .horizontal(|ui| {
                    let label = ui.label(crate::localization::text("Playback grid (ticks)"));
                    ui.add(egui::DragValue::new(&mut app.ops.rtp_quantize_grid).range(1..=16 * soundcraft_time::TICKS_PER_QUARTER))
                        .labelled_by(label.id)
                        .changed()
                })
                .inner;
            if let Some(p) = rtp_params(changed, &app.ops) {
                let _ = app.engine.execute_merged("event.midi_rtp", &p, "rtp");
            }
            ui.horizontal(|ui| {
                if ui.button(crate::localization::text("Write to Notes")).clicked() {
                    let _ = app.run("track.write_midi_rtp", json!({}));
                }
                if ui.button(crate::localization::text("Clear")).clicked() {
                    let _ = app.run("event.midi_rtp", json!({"clear": true}));
                    app.ops.rtp_velocity = 0;
                    app.ops.rtp_transpose = 0;
                    app.ops.rtp_duration = 100.0;
                    app.ops.rtp_delay = 0;
                    app.ops.rtp_delay_ms = 0.0;
                    app.ops.rtp_delay_in_ms = false;
                    app.ops.rtp_quantize = false;
                    app.ops.rtp_quantize_grid = soundcraft_time::TICKS_PER_QUARTER / 4;
                }
            });
        });
    app.ui.show_rtp = open;
    end_clip_rtp_gesture(app, ctx);
}

fn end_clip_rtp_gesture(app: &mut SoundApp, ctx: &egui::Context) {
    if app.engine.merge_key() == Some(CLIP_RTP_GESTURE) && !ctx.input(|input| input.pointer.primary_down()) {
        app.engine.end_merge();
    }
}

fn clip_rtp_form(app: &mut SoundApp, ui: &mut egui::Ui) {
    let session = app.engine.session();
    let clips: Vec<_> = session
        .edit
        .selected_clips
        .iter()
        .copied()
        .filter(|&id| session.find_clip(id).is_some_and(|(_, clip)| matches!(clip.content, soundcraft_model::ClipContent::Midi { .. })))
        .collect();
    let Some(&first) = clips.first() else {
        ui.label(crate::localization::text("Select a MIDI clip."));
        return;
    };
    ui.label(crate::localization::text("Clip adjustments apply after the track’s playback settings."));
    let soundcraft_mix::MidiClipRtp { mut velocity, mut transpose, mut duration_percent } = soundcraft_mix::midi_clip_rtp(session, first);
    let mut params = serde_json::Map::new();
    if ui.add(egui::Slider::new(&mut velocity, -127..=127).text(crate::localization::text("Clip Velocity +"))).changed() {
        params.insert("velocity".to_owned(), json!(velocity));
    }
    if ui.add(egui::Slider::new(&mut transpose, -127..=127).text(crate::localization::text("Clip Transpose"))).changed() {
        params.insert("transpose".to_owned(), json!(transpose));
    }
    if ui.add(egui::Slider::new(&mut duration_percent, 1.0..=1000.0).text(crate::localization::text("Clip Duration %"))).changed() {
        params.insert("duration".to_owned(), json!(duration_percent));
    }
    if !params.is_empty() {
        params.insert("clips".to_owned(), json!(clips));
        if let Err(error) = app.engine.execute_merged("event.midi_clip_rtp", &Value::Object(params), CLIP_RTP_GESTURE) {
            app.ui.status = error.to_string();
        }
    }
    if ui.button(crate::localization::text("Clear Clip Adjustments")).clicked() {
        let _ = app.run("event.midi_clip_rtp", json!({"clips": clips, "clear": true}));
    }
}

/// Which of the form's controls the user changed this frame.
#[derive(Default, Clone, Copy)]
struct RtpChanged {
    velocity: bool,
    transpose: bool,
    duration: bool,
    delay: bool,
    quantize: bool,
    quantize_grid: bool,
}

/// A form change submits only the properties the user touched: the command stores each key it is
/// sent, so sending untouched ones would overwrite the target's values with the form's (#444).
fn rtp_params(changed: RtpChanged, ops: &OpsState) -> Option<Value> {
    let mut p = serde_json::Map::new();
    if changed.velocity {
        p.insert("velocity".into(), json!(ops.rtp_velocity));
    }
    if changed.transpose {
        p.insert("transpose".into(), json!(ops.rtp_transpose));
    }
    if changed.duration {
        p.insert("duration".into(), json!(ops.rtp_duration));
    }
    if changed.delay {
        let (key, delay) = if ops.rtp_delay_in_ms { ("delay_ms", json!(ops.rtp_delay_ms)) } else { ("delay", json!(ops.rtp_delay)) };
        p.insert(key.into(), delay);
    }
    if changed.quantize {
        p.insert("quantize".into(), json!(ops.rtp_quantize));
    }
    if changed.quantize_grid {
        p.insert("quantize_grid".into(), json!(ops.rtp_quantize_grid));
    }
    (!p.is_empty()).then_some(Value::Object(p))
}

/// Velocity, transpose, duration % and delay, as the form shows them.
pub type RtpValues = (i64, i64, f64, i64);

/// Fills the form from the tracks it edits whenever the targets or their stored values change
/// (selection, undo, a command), so it never shows (and a control change never writes back) stale
/// values (#444). A slider being dragged keeps its value until it is released.
fn sync_rtp_form(ops: &mut OpsState, s: &soundcraft_model::Session, targets: Vec<soundcraft_model::TrackId>, dragging: bool) {
    let values = rtp_form_values(s, &targets);
    let delay_ms = targets.first().and_then(|&track| soundcraft_mix::midi_rtp_delay_ms(s, track));
    let quantize = targets
        .first()
        .map(|&track| soundcraft_mix::midi_rtp_quantize(s, track))
        .map(|quantize| (quantize.enabled, quantize.grid_ticks))
        .unwrap_or((false, soundcraft_time::TICKS_PER_QUARTER / 4));
    let changed = ops.rtp_loaded != Some(values) || ops.rtp_loaded_ms != delay_ms || ops.rtp_loaded_quantize != Some(quantize);
    if ops.rtp_targets != targets || (changed && !dragging) {
        let (velocity, transpose, duration, delay) = values;
        ops.rtp_targets = targets;
        ops.rtp_loaded = Some(values);
        ops.rtp_loaded_ms = delay_ms;
        ops.rtp_loaded_quantize = Some(quantize);
        ops.rtp_velocity = velocity;
        ops.rtp_transpose = transpose;
        ops.rtp_duration = duration;
        ops.rtp_delay = delay;
        ops.rtp_delay_ms = delay_ms.unwrap_or(0.0);
        ops.rtp_delay_in_ms = delay_ms.is_some();
        (ops.rtp_quantize, ops.rtp_quantize_grid) = quantize;
    }
}

/// The values the form shows for `targets`: the first target's own Real-Time Properties, or the
/// neutral defaults when nothing is selected.
fn rtp_form_values(s: &soundcraft_model::Session, targets: &[soundcraft_model::TrackId]) -> RtpValues {
    let Some(&t) = targets.first() else { return (0, 0, 100.0, 0) };
    let value = |key: &str, d: f64| s.edit.value(&format!("rtp.{}.{key}", t.0), d);
    (
        value("velocity", 0.0).clamp(-127.0, 127.0) as i64,
        value("transpose", 0.0).clamp(-127.0, 127.0) as i64,
        value("duration", 100.0).clamp(1.0, 1000.0),
        value("delay", 0.0).clamp(-1e7, 1e7) as i64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretch_uses_start_over_end_and_scale_uses_end_over_start() {
        let (id, p) = tempo_ops_apply("stretch", 120.0, 60.0);
        assert_eq!(id, "event.tempo_stretch");
        assert!((p["factor"].as_f64().unwrap() - 2.0).abs() < 1e-9, "{p}");
        let (_, p) = tempo_ops_apply("stretch", 120.0, 120.0);
        assert!((p["factor"].as_f64().unwrap() - 1.0).abs() < 1e-9, "{p}");
        let (id, p) = tempo_ops_apply("scale", 120.0, 60.0);
        assert_eq!(id, "event.tempo_scale");
        assert!((p["factor"].as_f64().unwrap() - 0.5).abs() < 1e-9, "{p}");
        let (_, p) = tempo_ops_apply("stretch", f64::NAN, f64::INFINITY);
        assert!((p["factor"].as_f64().unwrap() - 1.0).abs() < 1e-9, "{p}");
        let (id, p) = tempo_ops_apply("linear", 100.0, 140.0);
        assert_eq!(id, "event.tempo_linear");
        assert_eq!(p["end_bpm"], 140.0);
    }

    /// One control moved: only its property is submitted, so the command cannot overwrite the
    /// target's other Real-Time Properties with the form's values (#444).
    #[test]
    fn rtp_submits_only_the_property_that_changed() {
        let ops = OpsState { rtp_velocity: 12, rtp_transpose: 7, rtp_duration: 50.0, rtp_delay: 480, ..OpsState::default() };
        let only_velocity = RtpChanged { velocity: true, ..RtpChanged::default() };
        assert_eq!(rtp_params(only_velocity, &ops), Some(json!({"velocity": 12})));
        let only_duration = RtpChanged { duration: true, ..RtpChanged::default() };
        assert_eq!(rtp_params(only_duration, &ops), Some(json!({"duration": 50.0})));
        assert_eq!(rtp_params(RtpChanged::default(), &ops), None, "no control moved, no command");
    }

    /// The form reads the target's own values when the window opens or the selection changes.
    #[test]
    fn the_rtp_form_shows_the_target_tracks_values() {
        let mut e = soundcraft_engine::Engine::default();
        e.execute("track.new", &json!({"kind": "instrument", "name": "Synth"})).unwrap();
        let t = e.session().tracks.last().unwrap().id;
        e.execute("event.midi_rtp", &json!({"track": t.0, "velocity": -12, "transpose": 7, "duration": 50.0, "delay": 480})).unwrap();
        assert_eq!(rtp_form_values(e.session(), &[]), (0, 0, 100.0, 0), "no target: the neutral defaults");
        assert_eq!(rtp_form_values(e.session(), &[t]), (-12, 7, 50.0, 480));
    }

    /// Undo keeps the same targets but changes their stored values: the form follows.
    #[test]
    fn the_rtp_form_follows_an_undo_on_the_same_targets() {
        let mut e = soundcraft_engine::Engine::default();
        e.execute("track.new", &json!({"kind": "instrument", "name": "Synth"})).unwrap();
        let t = e.session().tracks.last().unwrap().id;
        let mut ops = OpsState::default();
        sync_rtp_form(&mut ops, e.session(), vec![t], false);
        e.execute("event.midi_rtp", &json!({"track": t.0, "velocity": -12})).unwrap();
        sync_rtp_form(&mut ops, e.session(), vec![t], false);
        assert_eq!(ops.rtp_velocity, -12);
        e.execute("edit.undo", &json!({})).unwrap();
        sync_rtp_form(&mut ops, e.session(), vec![t], false);
        assert_eq!(ops.rtp_velocity, 0, "the form kept the undone value");
    }
}
