//! Secondary floating windows (Window menu).

use crate::SoundApp;
use crate::theme::{Tokens, mono};
use egui::{Color32, Sense, Ui, vec2};
use serde_json::{Value, json};
use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence, SysExEvent};
use soundcraft_model::{AutomationMode, ClipContent, ClipId, Session};
use soundcraft_playback::AudioConfig;
use soundcraft_playback::devices::{AudioSystem, DeviceInfo};
use std::sync::Arc;

mod clip_eq;
mod color_palette;
mod deck;
mod disk_usage;
mod io_path_color;
mod layout_transfer;
mod loudness;
mod machine_output;
mod transcript;
pub(crate) mod transcript_auto;
mod workspace;
pub(crate) use color_palette::ColorPaletteState;
pub(crate) use layout_transfer::portable_configurations;
pub(crate) use transcript::TranscriptWindow;
pub use workspace::WorkspaceColumnViews;
pub(crate) use workspace::{WorkspaceWindows, reveal_source_folder};

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    audio_health(app, ctx);
    loudness::show(app, ctx);
    automation(app, ctx);
    color_palette::show(app, ctx);
    disk_usage::show(app, ctx);
    system_usage(app, ctx);
    task_manager(app, ctx);
    metadata(app, ctx);
    event_list(app, ctx);
    midi_keyboard(app, ctx);
    workspace::show(app, ctx);
    transcript::show(app, ctx);
    configurations(app, ctx);
    playback_engine(app, ctx);
    io_setup(app, ctx);
    shortcuts_window(app, ctx);
    clip_effects(app, ctx);
}

fn audio_health(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_audio_health;
    win(ctx, &mut open, "Session Audio Health", vec2(620.0, 360.0), |ui| {
        let refresh = ui.button(crate::localization::text("Refresh Report")).clicked();
        if app.audio_health_report.is_none() || refresh {
            app.audio_health_report = Some(app.engine.execute("session.audio_health", &json!({})).map_err(|error| error.to_string()));
        }
        let Some(result) = &app.audio_health_report else { return };
        match result {
            Ok(report) => {
                ui.label(crate::localized_format!("{} audio clips checked · {} issues", report["audio_clips"], report["issue_count"]));
                ui.label(match report["active_audio_end_seconds"].as_f64() {
                    Some(seconds) => crate::localized_format!("Active audio ends at {seconds:.2} seconds", seconds = seconds),
                    None => crate::localization::text("Active audio end time is unknown (invalid session sample rate)").to_owned(),
                });
                ui.label(crate::localization::text("Includes alternate takes and muted clips. Refresh after editing."));
                ui.separator();
                if report["healthy"] == true {
                    ui.label(crate::localization::text("All audio clips have loaded media within source bounds."));
                }
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    if let Some(issues) = report["issues"].as_array() {
                        for issue in issues {
                            ui.group(|ui| {
                                let text = |key: &str| issue[key].as_str().unwrap_or("");
                                ui.label(crate::localized_format!(
                                    "{} / {} / {}{}",
                                    text("track"),
                                    text("playlist"),
                                    text("clip"),
                                    if issue["active"] == true { "" } else { crate::localization::text(" (alternate playlist)") }
                                ));
                                ui.label(text("message"));
                                if let Some(path) = issue["path"].as_str() {
                                    ui.label(path);
                                }
                            });
                        }
                    }
                });
                ui.separator();
                ui.label(crate::localization::text("Checks loaded media only, not files on disk, signal levels, plugins or routing."));
            }
            Err(error) => {
                ui.label(crate::localization::error_text(&error.to_string()));
            }
        }
    });
    app.ui.show_audio_health = open;
    if !open {
        app.audio_health_report = None;
    }
}

fn win(ctx: &egui::Context, open: &mut bool, title: &str, size: egui::Vec2, body: impl FnOnce(&mut egui::Ui)) {
    if !*open {
        return;
    }
    // The title is translated for display, but the id keeps the English source so a language
    // switch does not move or resize the window.
    egui::Window::new(crate::localization::text(title)).id(egui::Id::unique(title)).open(open).default_size(size).show(ctx, body);
}

fn automation(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_automation;
    win(ctx, &mut open, "Automation", vec2(260.0, 260.0), |ui| {
        let mut suspended = app.engine.session().edit.flag(soundcraft_model::AUTOMATION_SUSPENDED);
        if ui.checkbox(&mut suspended, crate::localization::text("Suspend Automation")).changed() {
            let _ = app.run("automation.suspend", json!({"value": suspended}));
        }
        ui.separator();
        ui.label(crate::localization::text("Write automation for the selected tracks:"));
        let tracks = app.engine.session().edit.selected_tracks.clone();
        ui.horizontal_wrapped(|ui| {
            for m in [
                AutomationMode::Off,
                AutomationMode::Read,
                AutomationMode::Touch,
                AutomationMode::Latch,
                AutomationMode::TouchLatch,
                AutomationMode::Write,
                AutomationMode::Trim,
            ] {
                if ui.button(crate::localization::text(m.label())).clicked() {
                    let ids: Vec<u64> = tracks.iter().map(|t| t.0).collect();
                    let _ = app.run("mix.automation_mode", json!({"tracks": ids, "mode": m.label()}));
                }
            }
        });
        let can_release = tracks.iter().any(|&track| app.can_release_latch(track));
        if ui.add_enabled(can_release, egui::Button::new(crate::localization::text("Release Latched Automation"))).clicked()
            && let Err(error) = app.run("automation.release_latched", json!({}))
        {
            app.ui.status = crate::localization::error_text(&error);
        }
        ui.separator();
        if app.ui.allow_latch_prime_in_stop {
            ui.horizontal_wrapped(|ui| {
                if let Some(at) = app.latch_punch_at {
                    ui.label(crate::localized_format!("Latch punch at sample {}", at));
                    if ui.add_enabled(!app.is_playing(), egui::Button::new(crate::localization::text("Clear Punch"))).clicked() {
                        let _ = app.run("automation.latch_prime", json!({"action": "clear_punch"}));
                    }
                }
                if ui.add_enabled(!app.is_playing(), egui::Button::new(crate::localization::text("Set Punch at Edit Insertion"))).clicked() {
                    let _ = app.run("automation.latch_prime", json!({"action": "set_punch"}));
                }
                if ui.add_enabled(app.can_prepare_saved_latch(), egui::Button::new(crate::localization::text("Resume Last Latch Pass"))).clicked() {
                    let _ = app.run("automation.latch_prime", json!({"action": "resume_last"}));
                }
            });
        }
        if !app.latch_primes.is_empty() {
            ui.horizontal(|ui| {
                ui.label(crate::localized_format!("Primed controls: {}", app.latch_primes.len()));
                if ui.button(crate::localization::text("Clear Latch Primes")).clicked() {
                    let _ = app.run("automation.latch_prime", json!({"action": "clear"}));
                }
            });
            ui.separator();
        }
        ui.label(crate::localization::text("Enabled parameters"));
        for kind in soundcraft_model::AutomationWriteType::ALL {
            let mut on = !app.engine.session().edit.flag(kind.disarmed_flag());
            if crate::widgets::checkbox(ui, &mut on, crate::localization::text(kind.label())).changed() {
                let _ = app.run("automation.write_enable", json!({"type": kind.id(), "value": on}));
            }
        }
        ui.separator();
        if let Some(controls) = app.volume_preview_controls() {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::localized_format!("Proposed faders: {}", controls));
                let stored = app.preview_auditions_stored();
                let (label, action) =
                    if stored { ("Listen to Proposed Automation", "audition_proposed") } else { ("Listen to Stored Automation", "audition_stored") };
                if ui.add_enabled(controls > 0, egui::Button::new(crate::localization::text(label))).clicked() {
                    let _ = app.run("automation.preview", json!({"action": action}));
                }
                if ui.add_enabled(controls > 0, egui::Button::new(crate::localization::text("Commit Preview"))).clicked()
                    && let Err(error) = app.run("automation.preview", json!({"action": "commit"}))
                {
                    app.ui.status = crate::localization::error_text(&error);
                }
                if ui.button(crate::localization::text("Cancel Preview")).clicked() {
                    let _ = app.run("automation.preview", json!({"action": "cancel"}));
                }
            });
        } else if ui.button(crate::localization::text("Preview Faders")).clicked()
            && let Err(error) = app.run("automation.preview", json!({"action": "begin"}))
        {
            app.ui.status = crate::localization::error_text(&error);
        }
        ui.separator();
        captured_automation_controls(app, ui);
        if ui.add_enabled(app.is_playing(), egui::Button::new(crate::localization::text("Write Back to Punch"))).clicked()
            && let Err(error) = app.run("automation.write_back_to_punch", json!({}))
        {
            app.ui.status = crate::localization::error_text(&error);
        }
        let mut write_to_end = app.automation_write_end.is_some();
        if ui.checkbox(&mut write_to_end, crate::localization::text("Write to End on Stop")).changed() {
            let _ = app.run("automation.write_to_end_on_stop", json!({"value": write_to_end}));
        }
        if let Some(end) = app.automation_write_end {
            ui.label(crate::localized_format!("Write endpoint at sample {}", end));
        }
        if ui.button(crate::localization::text("Write to Current")).clicked() {
            let _ = app.run("automation.write_to_current", json!({}));
        }
        if ui.button(crate::localization::text("Thin All")).clicked() {
            let _ = app.run("automation.thin_all", json!({}));
        }
    });
    app.ui.show_automation = open;
}

fn captured_automation_controls(app: &mut SoundApp, ui: &mut Ui) {
    if ui.button(crate::localization::text("Capture Shown Automation")).clicked() {
        let _ = app.run("automation.capture_current", json!({}));
    }
    let captured = app.engine.captured_automation_count();
    if captured > 0 {
        ui.label(crate::localized_format!("Captured controls: {}", captured));
        if ui.button(crate::localization::text("Add Shown Automation to Capture")).clicked() {
            let _ = app.run("automation.capture_current", json!({"append": true}));
        }
    }
    let capture_ready = captured > 0 && !app.engine.session().edit.selection.is_empty();
    if ui.add_enabled(capture_ready, egui::Button::new(crate::localization::text("Write Captured Automation"))).clicked() {
        let _ = app.run("automation.punch_capture", json!({}));
    }
    if ui.add_enabled(captured > 0, egui::Button::new(crate::localization::text("Write Capture to Next Breakpoints"))).clicked()
        && let Ok(result) = app.run("automation.punch_capture_to_next", json!({}))
        && let Some(skipped) = result["skipped"].as_u64().filter(|&n| n != 0)
    {
        app.ui.status = crate::localized_format!("Skipped {} captured controls with no later breakpoint.", skipped);
    }
}

#[cfg(test)]
mod captured_automation_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{AutoParam, ChannelFormat, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn automation_window_writes_capture_to_next_from_an_insertion() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let session = app.engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let lane = session.track_mut(track).unwrap().lane_mut(&AutoParam::Volume);
        lane.set_point(0, -18.0);
        lane.set_point(100, -6.0);
        lane.set_point(200, -10.0);
        session.edit.selection = Range::point(50);
        app.run("automation.capture_current", json!({"track": track, "parameters": ["volume"], "at": 0})).unwrap();

        let mut harness = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(720.0, 420.0))
            .build_ui_state(captured_automation_controls_ui, app);
        harness.run_steps(2);
        harness.get_by_label("Write Capture to Next Breakpoints").click();
        harness.run_steps(2);
        let lane = harness.state().engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();
        assert_eq!(lane.value_at(50, 0.0), -18.0);
        assert_eq!(lane.value_at(99, 0.0), -18.0);
        assert_eq!(lane.value_at(100, 0.0), -6.0);
        assert_eq!(lane.value_at(200, 0.0), -10.0);
    }

    fn captured_automation_controls_ui(ui: &mut egui::Ui, app: &mut SoundApp) {
        captured_automation_controls(app, ui);
    }
}

fn system_usage(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_system_usage;
    win(ctx, &mut open, "System Usage", vec2(320.0, 140.0), |ui| {
        ui.label(crate::localized_format!("UI frame time: {:.1} ms", app.frame_ms));
        ui.label(crate::localized_format!(
            "Audio: {}",
            app.player.as_ref().map_or_else(
                || crate::localization::text("No engine").to_owned(),
                |p| crate::localized_format!("{} @ {} Hz", p.device_name, p.device_rate)
            )
        ));
        let plugins: usize = app.engine.session().tracks.iter().map(|t| t.mixer.inserts.iter().flatten().count()).sum();
        ui.label(crate::localized_format!("Active plugin instances: {plugins}", plugins = plugins));
        ui.label(crate::localized_format!("Tracks: {}", app.engine.session().tracks.len()));
        ui.label(crate::localized_format!("Undo steps: {}", app.engine.undo_history().len()));
    });
    app.ui.show_system_usage = open;
}

fn task_manager(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_task_manager;
    win(ctx, &mut open, "Task Manager", vec2(360.0, 320.0), |ui| {
        let importing = app.imports.show_tasks(ui, app.doc_epoch);
        match &app.bounce {
            Some(b) => {
                ui.label(crate::localized_format!("Bouncing {} ({:.0}%)", b.path().display(), b.progress() * 100.0));
                ui.add(egui::ProgressBar::new(b.progress()));
            }
            None if app.media_tasks.is_empty() && !importing => {
                ui.label(crate::localization::text("No background tasks are running."));
            }
            None => {}
        }
        ui.checkbox(&mut app.ui.defer_media_during_playback, crate::localization::text("Defer media work during playback"))
            .on_hover_text(crate::localization::text("Pause media copies and Workspace indexing while the session plays or records."));
        app.media_tasks.show(ui, &app.services);
        ui.label(
            egui::RichText::new(crate::localization::text("Renders and AudioSuite processes run to completion before returning."))
                .small()
                .color(Tokens::current().text_dim),
        );
    });
    app.ui.show_task_manager = open;
}

fn metadata(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_metadata;
    win(ctx, &mut open, "Metadata Inspector", vec2(380.0, 260.0), |ui| {
        let s = app.engine.session();
        let (min, max) = soundcraft_engine::session_metadata::tempo_range(s);
        let tempo = if min == max {
            crate::localized_format!("{min} BPM", min = min)
        } else {
            crate::localized_format!("{min}–{max} BPM", min = min, max = max)
        };
        ui.label(egui::RichText::new(&s.name).strong());
        egui::Grid::new("meta").num_columns(2).striped(true).show(ui, |ui| {
            for (k, v) in [
                ("Sample rate", format!("{} Hz", s.sample_rate.hz())),
                ("Bit depth", crate::localization::text(crate::dialogs::session_depth_label(s.bit_depth)).into()),
                ("Tempo range", tempo),
                ("Timecode rate", s.frame_rate.label().to_string()),
                ("Tracks", s.tracks.len().to_string()),
                ("Clips", s.tracks.iter().map(|t| t.clips().len()).sum::<usize>().to_string()),
                ("Audio files", s.sources.len().to_string()),
                ("Markers", s.markers.len().to_string()),
                ("Length", s.format_position(s.content_end(), soundcraft_time::TimeFormat::MinSecs)),
            ] {
                ui.label(crate::localization::text(k));
                ui.label(v);
                ui.end_row();
            }
        });
        ui.separator();
        let credits = soundcraft_engine::session_metadata::SessionCredits::from_session(s);
        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
            for (label, value) in [
                ("Session title", credits.title),
                ("Artists", credits.artists.join(", ")),
                ("Contributors", credits.contributors.join(", ")),
                ("Recording location", credits.recording_location),
                ("Session comments", s.comments.clone()),
            ] {
                ui.label(egui::RichText::new(crate::localization::text(label)).strong());
                if value.is_empty() {
                    ui.label("—");
                } else {
                    ui.label(value);
                }
            }
        });
        if ui.button(crate::localization::text("Edit Session Metadata")).clicked() {
            app.dialogs.open = Some(crate::dialogs::Dialog::SessionCredits(crate::dialogs::CreditsDraft::new(s)));
        }
    });
    app.ui.show_metadata = open;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MidiEventFilter {
    #[default]
    All,
    Notes,
    ControlChanges,
    PitchBend,
    ChannelPressure,
    PolyPressure,
    ProgramChanges,
    SysEx,
}

impl MidiEventFilter {
    const ALL: [Self; 8] =
        [Self::All, Self::Notes, Self::ControlChanges, Self::PitchBend, Self::ChannelPressure, Self::PolyPressure, Self::ProgramChanges, Self::SysEx];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All events",
            Self::Notes => "Notes",
            Self::ControlChanges => "Control Changes (CC)",
            Self::PitchBend => "Pitch Bend",
            Self::ChannelPressure => "Channel Pressure",
            Self::PolyPressure => "Polyphonic Pressure",
            Self::ProgramChanges => "Program Changes",
            Self::SysEx => "System Exclusive",
        }
    }

    fn controller(kind: CtrlKind) -> Self {
        match kind {
            CtrlKind::Cc(_) => Self::ControlChanges,
            CtrlKind::PitchBend => Self::PitchBend,
            CtrlKind::ChannelPressure => Self::ChannelPressure,
            CtrlKind::PolyPressure(_) => Self::PolyPressure,
            CtrlKind::Program => Self::ProgramChanges,
        }
    }
}

enum MidiEventRow<'a> {
    Note(usize, &'a Note),
    Controller(&'a CtrlEvent),
    SysEx(&'a SysExEvent),
}

impl MidiEventRow<'_> {
    fn tick(&self) -> i64 {
        match self {
            Self::Note(_, note) => note.start,
            Self::Controller(event) => event.tick,
            Self::SysEx(event) => event.tick,
        }
    }
}

fn midi_event_rows(sequence: &Sequence, filter: MidiEventFilter) -> Vec<MidiEventRow<'_>> {
    let mut rows = Vec::new();
    if matches!(filter, MidiEventFilter::All | MidiEventFilter::Notes) {
        rows.extend(sequence.notes.iter().enumerate().map(|(index, note)| MidiEventRow::Note(index, note)));
    }
    if !matches!(filter, MidiEventFilter::Notes | MidiEventFilter::SysEx) {
        rows.extend(
            sequence
                .ctrls
                .iter()
                .filter(|event| filter == MidiEventFilter::All || filter == MidiEventFilter::controller(event.kind))
                .map(MidiEventRow::Controller),
        );
    }
    if matches!(filter, MidiEventFilter::All | MidiEventFilter::SysEx) {
        rows.extend(sequence.sysex.iter().map(MidiEventRow::SysEx));
    }
    rows.sort_by_key(MidiEventRow::tick);
    rows
}

pub(crate) struct EventListNoteDraft {
    clip: ClipId,
    index: usize,
    snapshot: Arc<Session>,
    start: String,
    pitch: String,
    length: String,
    focus_start: bool,
    error: Option<String>,
}

impl EventListNoteDraft {
    fn params(&self, session: &Session) -> Result<Value, &'static str> {
        fn notes(session: &Session, id: ClipId) -> Option<&[Note]> {
            let (_, clip) = session.find_clip(id)?;
            let ClipContent::Midi { sequence } = &clip.content else { return None };
            Some(&sequence.notes)
        }
        let Some(original_notes) = notes(&self.snapshot, self.clip) else { return Err("The note is no longer available.") };
        let Some(original) = original_notes.get(self.index) else { return Err("The note is no longer available.") };
        if notes(session, self.clip) != Some(original_notes) {
            return Err("The clip's notes changed. Reopen the note to edit it.");
        }
        let start = self
            .start
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|start| *start >= 0 || *start == original.start)
            .ok_or("Enter a start of zero ticks or later.")?;
        let pitch = self.pitch.trim().parse::<u8>().ok().filter(|pitch| *pitch <= 127).ok_or("Enter a MIDI pitch from 0 to 127.")?;
        let length = self
            .length
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|length| *length > 0 && start.checked_add(*length).is_some())
            .ok_or("Enter a positive duration in ticks.")?;
        let mut params = json!({"clip": self.clip.0, "index": self.index});
        if start != original.start {
            params["start_ticks"] = json!(start);
        }
        if pitch != original.pitch {
            params["pitch"] = json!(pitch);
        }
        if length != original.length {
            params["length_ticks"] = json!(length);
        }
        Ok(params)
    }
}

fn edit_event_list_note(app: &mut SoundApp, ui: &mut egui::Ui, clip: ClipId) {
    let Some(mut draft) = app.midi_event_note.take().filter(|draft| draft.clip == clip) else { return };
    ui.label(crate::localization::text("Edit MIDI Note"));
    ui.horizontal_wrapped(|ui| {
        for (label, field) in
            [("Note start (ticks)", &mut draft.start), ("Note pitch (MIDI number)", &mut draft.pitch), ("Note duration (ticks)", &mut draft.length)]
        {
            let label = ui.label(crate::localization::text(label));
            let input = ui.add(egui::TextEdit::singleline(field).desired_width(72.0)).labelled_by(label.id);
            if std::mem::take(&mut draft.focus_start) {
                input.request_focus();
            }
        }
    });
    let (apply, cancel) = ui
        .horizontal(|ui| {
            (ui.button(crate::localization::text("Apply Note Edit")).clicked(), ui.button(crate::localization::text("Cancel")).clicked())
        })
        .inner;
    if cancel {
        return;
    }
    if apply {
        match draft.params(app.engine.session()) {
            Ok(params) => {
                if params.get("start_ticks").is_none() && params.get("pitch").is_none() && params.get("length_ticks").is_none() {
                    return;
                }
                match app.run("midi.note_edit", params) {
                    Ok(result) => {
                        if let Some(index) = result["index"].as_u64().and_then(|index| usize::try_from(index).ok()) {
                            follow_event_list_edit(app, clip, draft.index, index);
                        }
                        return;
                    }
                    Err(error) => draft.error = Some(error),
                }
            }
            Err(error) => draft.error = Some(crate::localization::text(error).to_owned()),
        }
    }
    if let Some(error) = &draft.error {
        ui.colored_label(Tokens::current().rec, error);
    }
    ui.separator();
    app.midi_event_note = Some(draft);
}

fn follow_event_list_edit(app: &mut SoundApp, clip: ClipId, from: usize, to: usize) {
    for selected in app.midi.selected.iter_mut().filter(|note| note.clip == clip) {
        selected.index = match selected.index {
            index if index == from => to,
            index if from < index && index <= to => index - 1,
            index if to <= index && index < from => index + 1,
            index => index,
        };
    }
}

/// Display the selected clip's MIDI events. Note velocity and deletion keep their original note indices.
fn event_list(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_event_list;
    win(ctx, &mut open, "MIDI Event List", vec2(420.0, 360.0), |ui| {
        let filter = &mut app.midi_event_filter;
        ui.horizontal(|ui| {
            egui::ComboBox::from_label(crate::localization::text("Event type")).selected_text(crate::localization::text(filter.label())).show_ui(
                ui,
                |ui| {
                    for choice in MidiEventFilter::ALL {
                        ui.selectable_value(filter, choice, crate::localization::text(choice.label()));
                    }
                },
            );
            if ui.add_enabled(*filter != MidiEventFilter::All, egui::Button::new(crate::localization::text("Clear Filter"))).clicked() {
                *filter = MidiEventFilter::All;
            }
        });
        let filter = *filter;
        let Some(cid) = crate::midi_editor::target_clip(app) else {
            app.midi_event_note = None;
            ui.label(crate::localization::text("Select a MIDI clip."));
            return;
        };
        edit_event_list_note(app, ui, cid);
        let session = app.engine.session_arc();
        let Some((_, clip)) = session.find_clip(cid) else { return };
        let ClipContent::Midi { sequence } = &clip.content else { return };
        let rows = midi_event_rows(sequence, filter);
        if rows.is_empty() {
            ui.label(crate::localization::text("No events match the filter."));
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("evl").num_columns(6).striped(true).show(ui, |ui| {
                for h in ["Start (ticks)", "Event", "Channel", "Value", "Length", ""] {
                    ui.label(egui::RichText::new(crate::localization::text(h)).strong());
                }
                ui.end_row();
                for row in rows {
                    ui.label(egui::RichText::new(row.tick().to_string()).font(mono(11.0)));
                    event_list_row(app, ui, cid, row, &session);
                    ui.end_row();
                }
            });
        });
    });
    app.ui.show_event_list = open;
    if !open {
        app.midi_event_note = None;
    }
}

fn event_list_row(app: &mut SoundApp, ui: &mut egui::Ui, cid: ClipId, row: MidiEventRow<'_>, session: &Arc<Session>) {
    match row {
        MidiEventRow::Note(index, note) => {
            ui.label(soundcraft_midi::note_name(note.pitch));
            ui.label((u16::from(note.channel) + 1).to_string());
            let mut velocity = i64::from(note.velocity);
            if ui.add(egui::DragValue::new(&mut velocity).range(1..=127)).accessible_name(crate::localization::text("Note velocity")).changed() {
                let _ = app.engine.execute("midi.note_edit", &json!({"clip": cid.0, "index": index, "velocity": velocity}));
            }
            ui.label(note.length.to_string());
            ui.horizontal(|ui| {
                let note_name = soundcraft_midi::note_name(note.pitch);
                let edit_name = crate::localized_format!("Edit note {note} at tick {tick}", note = note_name, tick = note.start);
                if ui.button(crate::localization::text("Edit")).accessible_name(edit_name).clicked() {
                    app.midi_event_note = Some(EventListNoteDraft {
                        clip: cid,
                        index,
                        snapshot: Arc::clone(session),
                        start: note.start.to_string(),
                        pitch: note.pitch.to_string(),
                        length: note.length.to_string(),
                        focus_start: true,
                        error: None,
                    });
                }
                if crate::widgets::close_button(ui, "Delete note").clicked() {
                    let _ = app.run("midi.note_delete", json!({"clip": cid.0, "indices": [index]}));
                }
            });
        }
        MidiEventRow::Controller(event) => {
            let name = match event.kind {
                CtrlKind::Cc(number) => crate::localized_format!("CC {number}", number = number),
                CtrlKind::PolyPressure(key) => crate::localized_format!("Polyphonic Pressure {note}", note = soundcraft_midi::note_name(key)),
                kind => crate::localization::text(MidiEventFilter::controller(kind).label()).to_owned(),
            };
            ui.label(name);
            ui.label((u16::from(event.channel) + 1).to_string());
            ui.label(event.value.to_string());
            ui.label("");
            ui.label("");
        }
        MidiEventRow::SysEx(event) => {
            ui.label(crate::localization::text(MidiEventFilter::SysEx.label()));
            ui.label("");
            ui.label(crate::localized_format!("{count} bytes", count = event.data.len()));
            ui.label("");
            ui.label("");
        }
    }
}

fn midi_keyboard(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_midi_keyboard;
    win(ctx, &mut open, "MIDI Keyboard", vec2(640.0, 190.0), |ui| {
        crate::midi_keyboard::controls(app, ui);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (name, field) in [
                ("Step length (ticks)", egui::DragValue::new(&mut app.ops.step_duration_ticks).range(1..=soundcraft_time::TICKS_PER_QUARTER * 64)),
                ("Tuplet notes", egui::DragValue::new(&mut app.ops.step_tuplet_notes).range(1..=16)),
                ("In time of", egui::DragValue::new(&mut app.ops.step_tuplet_in_time_of).range(1..=16)),
                ("Gate (%)", egui::DragValue::new(&mut app.ops.step_gate_percent).range(1..=100)),
            ] {
                let label = ui.label(crate::localization::text(name));
                ui.add(field).labelled_by(label.id);
            }
        });
        ui.checkbox(&mut app.midi_step.enabled, crate::localization::text("Step Input from MIDI"));
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(400.0), 80.0), Sense::click());
        let resp = resp.accessible_name(crate::localization::text("Step input keys"));
        let whites = 28;
        let w = r.width() / whites as f32;
        let mut wi = 0;
        let base = 48u8;
        let mut clicked: Option<u8> = None;
        let pos = resp.interact_pointer_pos();
        for p in base..base + 48 {
            if !matches!(p % 12, 1 | 3 | 6 | 8 | 10) {
                let kr = egui::Rect::from_min_size(egui::pos2(r.min.x + wi as f32 * w, r.min.y), vec2(w - 1.0, r.height()));
                ui.painter().rect_filled(kr, 2.0, Color32::from_rgb(235, 235, 235));
                if resp.clicked() && pos.is_some_and(|q| kr.contains(q)) {
                    clicked = Some(p);
                }
                wi += 1;
            }
        }
        wi = 0;
        for p in base..base + 48 {
            if matches!(p % 12, 1 | 3 | 6 | 8 | 10) {
                let kr = egui::Rect::from_min_size(egui::pos2(r.min.x + wi as f32 * w - w * 0.3, r.min.y), vec2(w * 0.6, r.height() * 0.6));
                ui.painter().rect_filled(kr, 2.0, Color32::from_rgb(20, 20, 20));
                if resp.clicked() && pos.is_some_and(|q| kr.contains(q)) {
                    clicked = Some(p);
                }
            } else {
                wi += 1;
            }
        }
        if let Some(pitch) = clicked
            && let Some(track) = app.step_input_track()
        {
            app.enter_step(track, [(pitch, 100)]);
        }
        ui.label(
            egui::RichText::new(crate::localization::text(if app.midi_step.enabled {
                "Play a note or chord and release the keys to enter one step."
            } else {
                "Click keys to step-enter notes into the selected MIDI clip at the insertion point."
            }))
            .small(),
        );
    });
    app.ui.show_midi_keyboard = open;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum LayoutScope {
    #[default]
    All,
    Edit,
    Mix,
}

impl LayoutScope {
    fn parse(value: Option<&Value>) -> Result<Self, String> {
        match value.and_then(Value::as_str) {
            None if value.is_none() => Ok(Self::All),
            Some("all") => Ok(Self::All),
            Some("edit") => Ok(Self::Edit),
            Some("mix") => Ok(Self::Mix),
            _ => Err("window configuration scope must be all, edit, or mix".into()),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Edit => "edit",
            Self::Mix => "mix",
        }
    }

    fn label(self) -> &'static str {
        crate::localization::text(match self {
            Self::All => "All Windows",
            Self::Edit => "Edit Window",
            Self::Mix => "Mix Window",
        })
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::All => &[],
            Self::Edit => {
                &["docking", "edit_views", "show_tracks_list", "show_clip_list", "show_memory_locations", "show_undo_history", "show_universe"]
            }
            Self::Mix => &["mix_docking", "mix_views", "narrow_mix"],
        }
    }
}

#[derive(Default)]
pub(crate) struct LayoutHistory {
    scope: LayoutScope,
    active: Option<usize>,
    undo: Vec<LayoutChange>,
    redo: Vec<LayoutChange>,
    import: layout_transfer::Import,
}

impl LayoutHistory {
    pub(super) fn active(&self, configurations: usize) -> Option<usize> {
        self.active.filter(|&index| index < configurations)
    }

    fn configuration_removed(&mut self, index: usize) {
        let reindex = |active: &mut Option<usize>| {
            *active = active.and_then(|active| match active.cmp(&index) {
                std::cmp::Ordering::Less => Some(active),
                std::cmp::Ordering::Equal => None,
                std::cmp::Ordering::Greater => Some(active - 1),
            });
        };
        reindex(&mut self.active);
        for entry in self.undo.iter_mut().chain(&mut self.redo) {
            reindex(&mut entry.before_active);
            reindex(&mut entry.after_active);
        }
    }
}

#[derive(Clone)]
struct LayoutChange {
    before: Value,
    after: Value,
    before_active: Option<usize>,
    after_active: Option<usize>,
}

fn layout_snapshot(app: &SoundApp, scope: LayoutScope) -> Result<Value, String> {
    let mut snap = app.ui.clone();
    snap.configurations.clear();
    snap.favorite_plugins.clear();
    snap.workspace_favorite_folders.clear();
    snap.workspace_asset_favorites = Default::default();
    snap.workspace_asset_ratings = Default::default();
    snap.workspace_library_roots.clear();
    snap.shared_project_cache_root = None;
    snap.workspace_transfer_only_roots.clear();
    snap.workspace_column_views = Default::default();
    snap.defer_media_during_playback = false;
    snap.insert_default_presets.clear();
    snap.plugin_menu_organization = Default::default();
    snap.renderer_monitor_default = Default::default();
    snap.renderer_monitor_presets.clear();
    snap.default_eq = None;
    snap.default_dynamics = None;
    snap.group_link_presets.clear();
    snap.docking_version = crate::docking::LAYOUT_VERSION;
    let mut value = serde_json::to_value(&snap).map_err(|error| error.to_string())?;
    let Some(fields) = value.as_object_mut() else { return Err("window settings could not be recorded".into()) };
    if scope != LayoutScope::All {
        fields.retain(|key, _| key == "docking_version" || scope.fields().contains(&key.as_str()));
    }
    fields.insert("layout_scope".into(), json!(scope.id()));
    Ok(value)
}

pub(crate) fn configuration_command(app: &mut SoundApp, command: &str, params: &Value) -> Result<Value, String> {
    match command {
        "window.config_new" | "window.config_update" => save_configuration(app, params, command == "window.config_update"),
        "window.config_import" => layout_transfer::command(app, params),
        "window.config_recall" => {
            let index = params.get("index").and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok()).unwrap_or(usize::MAX);
            let saved = app.ui.configurations.get(index).map(|(_, saved)| saved.clone()).ok_or("select a saved window configuration")?;
            let changed = recall_tracked(app, &saved, index)?;
            Ok(json!({"changed": changed}))
        }
        "window.layout_undo" | "window.layout_redo" => {
            let changed = step_layout(app, command == "window.layout_redo")?;
            Ok(json!({"changed": changed}))
        }
        _ => Err("unknown window configuration command".into()),
    }
}

fn save_configuration(app: &mut SoundApp, params: &Value, update: bool) -> Result<Value, String> {
    let index = if update {
        Some(
            app.layout_history
                .active(app.ui.configurations.len())
                .ok_or_else(|| crate::localization::text("Recall a window configuration before updating it.").to_owned())?,
        )
    } else {
        None
    };
    let old = index.and_then(|index| app.ui.configurations.get(index));
    let scope = LayoutScope::parse(params.get("scope").or_else(|| old.and_then(|(_, saved)| saved.get("layout_scope"))))?;
    match scope {
        LayoutScope::All => crate::docking::validate(&app.ui.docking).and_then(|()| crate::docking::validate_mix(&app.ui.mix_docking))?,
        LayoutScope::Edit => crate::docking::validate(&app.ui.docking)?,
        LayoutScope::Mix => crate::docking::validate_mix(&app.ui.mix_docking)?,
    }
    let name = params.get("name").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned);
    let snapshot = layout_snapshot(app, scope)?;
    if let Some(index) = index {
        let (old_name, old_snapshot) = &mut app.ui.configurations[index];
        if let Some(name) = name {
            *old_name = name;
        }
        *old_snapshot = snapshot;
    } else {
        let n = app.ui.configurations.len() + 1;
        app.ui.configurations.push((name.unwrap_or_else(|| format!("Configuration {n}")), snapshot));
        app.layout_history.active = Some(n - 1);
    }
    Ok(json!({"configurations": app.ui.configurations.len(), "active": app.layout_history.active}))
}

fn recall_tracked(app: &mut SoundApp, saved: &Value, index: usize) -> Result<bool, String> {
    let scope = LayoutScope::parse(saved.get("layout_scope"))?;
    let before = layout_snapshot(app, scope)?;
    let before_active = app.layout_history.active;
    apply_configuration(app, saved, scope, false)?;
    let after = layout_snapshot(app, scope)?;
    let after_active = Some(index);
    app.layout_history.active = after_active;
    if before == after && before_active == after_active {
        return Ok(false);
    }
    if app.layout_history.undo.len() >= 32 {
        app.layout_history.undo.remove(0);
    }
    app.layout_history.undo.push(LayoutChange { before, after, before_active, after_active });
    app.layout_history.redo.clear();
    Ok(true)
}

fn step_layout(app: &mut SoundApp, redo: bool) -> Result<bool, String> {
    let from = if redo { &app.layout_history.redo } else { &app.layout_history.undo };
    let Some(change) = from.last().cloned() else { return Ok(false) };
    let saved = if redo { &change.after } else { &change.before };
    let scope = LayoutScope::parse(saved.get("layout_scope"))?;
    apply_configuration(app, saved, scope, false)?;
    app.layout_history.active = if redo { change.after_active } else { change.before_active };
    if redo {
        app.layout_history.redo.pop();
        app.layout_history.undo.push(change);
    } else {
        app.layout_history.undo.pop();
        app.layout_history.redo.push(change);
    }
    Ok(true)
}

/// Capture, recall or navigate the saved layouts without changing the session edit history.
fn configurations(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_configurations;
    win(ctx, &mut open, "Window Configurations", vec2(320.0, 240.0), |ui| {
        ui.horizontal(|ui| {
            let scope = &mut app.layout_history.scope;
            egui::ComboBox::from_label(crate::localization::text("Configuration Scope")).selected_text(scope.label()).show_ui(ui, |ui| {
                for value in [LayoutScope::All, LayoutScope::Edit, LayoutScope::Mix] {
                    ui.selectable_value(scope, value, value.label());
                }
            });
            if ui.button(crate::localization::text("New Configuration…")).clicked() {
                let _ = app.run("window.config_new", json!({"scope": app.layout_history.scope.id()}));
            }
        });
        ui.separator();
        let names: Vec<_> = app.ui.configurations.iter().map(|(name, _)| name.clone()).collect();
        for (i, name) in names.iter().enumerate() {
            ui.horizontal(|ui| {
                let active = app.layout_history.active == Some(i);
                if ui.add(egui::Button::new(format!("{}  {name}", i + 1)).selected(active)).clicked() {
                    let _ = app.run("window.config_recall", json!({"index": i}));
                }
                if crate::widgets::close_button(ui, "Remove configuration").clicked() {
                    app.ui.configurations.remove(i);
                    app.layout_history.configuration_removed(i);
                }
            });
        }
        ui.horizontal(|ui| {
            for (label, command, enabled) in [
                ("Undo Layout Recall", "window.layout_undo", !app.layout_history.undo.is_empty()),
                ("Redo Layout Recall", "window.layout_redo", !app.layout_history.redo.is_empty()),
            ] {
                if ui.add_enabled(enabled, egui::Button::new(crate::localization::text(label))).clicked() {
                    let _ = app.run(command, json!({}));
                }
            }
        });
        layout_transfer::show(app, ui);
    });
    app.ui.show_configurations = open;
}

/// Restore a window layout while retaining current application preferences and any open draft.
/// A configuration saved before the current panel layouts gets the default layouts.
pub fn recall_configuration(app: &mut SoundApp, saved: &Value) -> Result<(), String> {
    let scope = LayoutScope::parse(saved.get("layout_scope"))?;
    apply_configuration(app, saved, scope, true)
}

fn apply_configuration(app: &mut SoundApp, saved: &Value, scope: LayoutScope, sync_history_limit: bool) -> Result<(), String> {
    if scope.fields().iter().any(|&field| saved.get(field).is_none()) {
        return Err("scoped configuration is incomplete".into());
    }
    let mut saved = layout_transfer::for_recall(&app.ui, saved, scope)?;
    crate::docking::reset_old_layouts(&mut saved);
    let mut st = serde_json::from_value::<crate::UiState>(saved).map_err(|error| error.to_string())?;
    if scope != LayoutScope::All {
        return apply_scoped_configuration(app, st, scope);
    }
    crate::docking::validate(&st.docking).and_then(|()| crate::docking::validate_mix(&st.mix_docking))?;
    st.configurations = app.ui.configurations.clone();
    st.theme = app.ui.theme;
    // Language is a global preference like the theme: recalling a configuration keeps the current one.
    st.language = app.ui.language;
    st.show_preferences = app.ui.show_preferences;
    st.preferences_page = app.ui.preferences_page;
    st.preferences_window_pos = app.ui.preferences_window_pos;
    st.reduce_visual_effects = app.ui.reduce_visual_effects;
    st.tooltips = app.ui.tooltips;
    st.undo_levels = app.ui.undo_levels.clamp(1, 64);
    st.undo_history_show_timestamps = app.ui.undo_history_show_timestamps;
    st.keep_hidden_track_numbers = app.ui.keep_hidden_track_numbers;
    st.edit_selection_follows_clip_list = app.ui.edit_selection_follows_clip_list;
    st.sends_default = app.ui.sends_default;
    st.show_send_assignment_meter = app.ui.show_send_assignment_meter;
    st.absolute_group_pan = app.ui.absolute_group_pan;
    st.delay_time_mode = app.ui.delay_time_mode;
    st.zoom_toggle = app.ui.zoom_toggle;
    st.edit_length_seconds = app.ui.edit_length_seconds;
    st.release_input_on_disarm = app.ui.release_input_on_disarm;
    st.auto_name_separated_clips = app.ui.auto_name_separated_clips;
    st.preserve_fades_when_editing = app.ui.preserve_fades_when_editing;
    st.auto_name_memory_locations = app.ui.auto_name_memory_locations;
    st.auto_marker_color = app.ui.auto_marker_color;
    st.clip_gain_nudge_db = app.ui.clip_gain_nudge_db;
    st.audio_clip_double_click = app.ui.audio_clip_double_click;
    st.fade_presets = app.ui.fade_presets.clone();
    st.midi_clip_double_click_separate = app.ui.midi_clip_double_click_separate;
    st.midi_controller_pencil_ms = app.ui.midi_controller_pencil_ms;
    st.new_tracks_tick_timebase = app.ui.new_tracks_tick_timebase;
    st.new_audio_tracks_elastic = app.ui.new_audio_tracks_elastic.clone();
    st.new_playlists_at_top = app.ui.new_playlists_at_top;
    st.show_target_playlists_after_send = app.ui.show_target_playlists_after_send;
    st.auto_click_track = app.ui.auto_click_track;
    st.enable_automation_in_record = app.ui.enable_automation_in_record;
    st.console_monitor_indicators = app.ui.console_monitor_indicators;
    st.mute_armed_while_stopped = app.ui.mute_armed_while_stopped;
    st.clear_range_on_musical_editor_open = app.ui.clear_range_on_musical_editor_open;
    st.after_write = app.ui.after_write;
    st.trim_coalesce = app.ui.trim_coalesce;
    st.include_sends_in_trim = app.ui.include_sends_in_trim;
    st.automation_match_ms = app.ui.automation_match_ms;
    st.thin_automation_after_pass = app.ui.thin_automation_after_pass;
    st.auto_arm_plugin_automation = app.ui.auto_arm_plugin_automation;
    st.automation_thin_tolerance = app.ui.automation_thin_tolerance;
    st.recent_sessions = app.ui.recent_sessions.clone();
    st.favorite_plugins = app.ui.favorite_plugins.clone();
    st.workspace_favorite_folders.clone_from(&app.ui.workspace_favorite_folders);
    st.workspace_asset_favorites.clone_from(&app.ui.workspace_asset_favorites);
    st.workspace_asset_ratings.clone_from(&app.ui.workspace_asset_ratings);
    st.workspace_library_roots.clone_from(&app.ui.workspace_library_roots);
    st.shared_project_cache_root.clone_from(&app.ui.shared_project_cache_root);
    st.workspace_transfer_only_roots.clone_from(&app.ui.workspace_transfer_only_roots);
    st.workspace_column_views.clone_from(&app.ui.workspace_column_views);
    st.defer_media_during_playback = app.ui.defer_media_during_playback;
    st.insert_default_presets = app.ui.insert_default_presets.clone();
    st.plugin_menu_organization = app.ui.plugin_menu_organization;
    st.renderer_monitor_default = app.ui.renderer_monitor_default;
    st.renderer_monitor_presets.clone_from(&app.ui.renderer_monitor_presets);
    st.default_eq = app.ui.default_eq.clone();
    st.default_dynamics = app.ui.default_dynamics.clone();
    st.group_link_presets = app.ui.group_link_presets.clone();
    st.session_locations = app.ui.session_locations.clone();
    st.session_templates = app.ui.session_templates.clone();
    st.historical_checkpoints = app.ui.historical_checkpoints;
    st.score_entry = app.ui.score_entry;
    st.show_configurations = true;
    crate::docking::cancel_replaced_state(app, &st);
    if sync_history_limit {
        app.engine.set_history_limit(st.undo_levels);
    }
    app.ui = st;
    Ok(())
}

fn apply_scoped_configuration(app: &mut SoundApp, saved: crate::UiState, scope: LayoutScope) -> Result<(), String> {
    let mut next = app.ui.clone();
    match scope {
        LayoutScope::Edit => {
            crate::docking::validate(&saved.docking)?;
            next.docking = saved.docking;
            next.edit_views = saved.edit_views;
            next.show_tracks_list = saved.show_tracks_list;
            next.show_clip_list = saved.show_clip_list;
            next.show_memory_locations = saved.show_memory_locations;
            next.show_undo_history = saved.show_undo_history;
            next.show_universe = saved.show_universe;
        }
        LayoutScope::Mix => {
            crate::docking::validate_mix(&saved.mix_docking)?;
            next.mix_docking = saved.mix_docking;
            next.mix_views = saved.mix_views;
            next.narrow_mix = saved.narrow_mix;
        }
        LayoutScope::All => return Ok(()),
    }
    crate::docking::cancel_replaced_state(app, &next);
    app.ui = next;
    Ok(())
}

#[cfg(test)]
mod configuration_tests {
    use super::{SoundApp, configurations, json};
    use egui_kittest::{Harness, kittest::Queryable};

    fn configuration_panel(app: SoundApp) -> Harness<'static, SoundApp> {
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .build_ui_state(|ui, app: &mut SoundApp| configurations(app, ui.ctx()), app);
        h.run_steps(3);
        h
    }

    #[test]
    fn a_mix_only_configuration_recalls_its_controls_without_replacing_the_edit_layout() {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        app.ui.show_configurations = true;
        app.ui.mix_views = vec!["io".into(), "comments".into()];
        app.ui.narrow_mix = true;
        app.run("window.config_new", json!({"scope": "mix", "name": "Mix only"})).unwrap();
        assert!(app.ui.configurations[0].1.get("docking").is_none());
        app.ui.mix_views.clear();
        app.ui.narrow_mix = false;
        app.ui.edit_views = vec!["color".into()];
        app.ui.show_tracks_list = false;
        let edit_docking = app.ui.docking.clone();
        let mut h = configuration_panel(app);
        h.get_by_label("1  Mix only").click();
        h.run_steps(2);
        let ui = &h.state().ui;
        assert!(ui.narrow_mix);
        assert_eq!(ui.mix_views, ["io", "comments"]);
        assert_eq!(ui.edit_views, ["color"]);
        assert_eq!(ui.docking, edit_docking);
        assert!(!ui.show_tracks_list);
    }

    #[test]
    fn manual_and_automatic_updates_save_only_the_recalled_configuration() {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        app.ui.show_configurations = true;
        app.run("window.config_new", json!({"scope": "edit", "name": "A"})).unwrap();
        app.run("ui.dock", json!({"operation": "float", "panel": "tracks", "rect": [80, 90, 260, 400]})).unwrap();
        app.run("window.config_new", json!({"scope": "edit", "name": "B"})).unwrap();
        let a = app.ui.configurations[0].clone();
        let b = app.ui.configurations[1].clone();
        let project = app.engine.session_arc();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_step_dt(0.25).build_ui_state(
            |ui, app: &mut SoundApp| {
                configurations(app, ui.ctx());
                crate::extra_windows::show(app, ui.ctx());
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("1  A").click();
        h.run_steps(2);
        let app = h.state_mut();
        assert_eq!(app.layout_history.active, Some(0));
        app.run("ui.dock", json!({"operation": "float", "panel": "clips", "rect": [280, 140, 260, 320]})).unwrap();
        let manual = super::layout_snapshot(app, super::LayoutScope::Edit).unwrap();
        crate::menus::invoke_menu(app, "window.config_update", "Window > Configurations > Update Active Configuration");
        assert_ne!(manual, a.1);
        assert_eq!(app.ui.configurations, [("A".into(), manual.clone()), b.clone()]);

        app.run("window.config_auto_update", json!({"value": true})).unwrap();
        app.run("ui.dock", json!({"operation": "float", "panel": "tracks", "rect": [430, 280, 230, 410]})).unwrap();
        let automatic = super::layout_snapshot(app, super::LayoutScope::Edit).unwrap();
        assert_ne!(automatic, manual);
        h.run_steps(12);
        let app = h.state();
        assert_eq!(app.ui.configurations, [("A".into(), automatic), b]);
        assert!(std::sync::Arc::ptr_eq(&app.engine.session_arc(), &project));
    }

    #[test]
    fn undo_and_redo_of_layout_recall_never_consume_edit_history() {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        app.ui.show_configurations = true;
        app.ui.edit_views = vec!["io".into()];
        app.run("window.config_new", json!({"scope": "edit", "name": "Editing"})).unwrap();
        app.ui.edit_views = vec!["comments".into()];
        let clip = app.engine.session().track_by_name("Kick").unwrap().clips()[0].id;
        app.engine.execute("clip.gain", &json!({"clip": clip, "db": -3.0})).unwrap();
        let project = app.engine.session_arc();
        let edits = app.engine.timed_undo_history();
        let mut h = configuration_panel(app);
        h.get_by_label("1  Editing").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.edit_views, ["io"]);
        h.get_by_label("Undo Layout Recall").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.edit_views, ["comments"]);
        h.get_by_label("Redo Layout Recall").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.edit_views, ["io"]);
        assert_eq!(h.state().engine.timed_undo_history(), edits);
        assert!(std::sync::Arc::ptr_eq(&h.state().engine.session_arc(), &project));
    }
}

/// The audio systems as last enumerated (enumerating probes devices: done when the window opens
/// and on Refresh, not every frame).
fn audio_systems(ctx: &egui::Context, refresh: bool) -> Arc<Vec<AudioSystem>> {
    let id = egui::Id::unique("audio_systems");
    if !refresh && let Some(s) = ctx.data(|d| d.get_temp::<Arc<Vec<AudioSystem>>>(id)) {
        return s;
    }
    let s = Arc::new(soundcraft_playback::devices::audio_systems());
    ctx.data_mut(|d| d.insert_temp(id, Arc::clone(&s)));
    s
}

/// The system a config means (its own, else the default one) in an enumeration.
fn chosen_system<'a>(systems: &'a [AudioSystem], cfg: &AudioConfig) -> Option<&'a AudioSystem> {
    cfg.system
        .as_deref()
        .and_then(|n| systems.iter().find(|s| s.name.eq_ignore_ascii_case(n)))
        .or_else(|| systems.iter().find(|s| s.is_default))
        .or(systems.first())
}

/// The device a config means (by name, else the system default).
fn chosen_device<'a>(devices: &'a [DeviceInfo], name: Option<&str>) -> Option<&'a DeviceInfo> {
    name.and_then(|n| devices.iter().find(|d| d.name == n)).or_else(|| devices.iter().find(|d| d.is_default))
}

/// Device picker with a Default entry and channel counts, labelled for accessibility.
fn device_combo(ui: &mut egui::Ui, id: &str, name: &str, value: &mut Option<String>, devices: &[DeviceInfo]) {
    let default = devices.iter().find(|d| d.is_default).map_or_else(|| crate::localization::text("none").to_string(), |d| d.name.clone());
    let shown = value.clone().unwrap_or_else(|| crate::localized_format!("Default ({default})", default = default));
    let combo = egui::ComboBox::from_id_salt(id).width(300.0).selected_text(shown).show_ui(ui, |ui| {
        ui.selectable_value(value, None, crate::localized_format!("Default ({default})", default = default));
        for d in devices {
            ui.selectable_value(value, Some(d.name.clone()), format!("{} ({} ch)", d.name, d.max_channels));
        }
    });
    combo.response.accessible_name(crate::localization::text(name));
}

fn auxiliary_device_combo(ui: &mut egui::Ui, id: &str, name: &str, value: &mut Option<String>, devices: &[DeviceInfo], primary: Option<&str>) {
    let label = ui.label(crate::localization::text(name));
    let none = crate::localization::text("None");
    egui::ComboBox::from_id_salt(id)
        .width(300.0)
        .selected_text(value.as_deref().unwrap_or(none))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, none);
            for device in devices.iter().filter(|device| device.max_channels >= 2 && Some(device.name.as_str()) != primary) {
                ui.selectable_value(value, Some(device.name.clone()), &device.name);
            }
        })
        .response
        .labelled_by(label.id);
}

fn auxiliary_status(ui: &mut egui::Ui, label: &str, status: Option<Result<Option<&str>, String>>) {
    ui.label(crate::localization::text(label));
    match status {
        Some(Ok(Some(name))) => {
            ui.label(name);
        }
        Some(Err(error)) => {
            ui.label(error);
        }
        _ => {
            ui.label(crate::localization::text("Not open"));
        }
    }
    ui.end_row();
}

/// Optional-number picker with a Device default entry and a unit, labelled for accessibility.
fn number_combo(ui: &mut egui::Ui, id: &str, name: &str, value: &mut Option<u32>, options: &[u32], unit: &str) {
    let shown = value.map_or_else(
        || crate::localization::text("Device default").to_string(),
        |v| crate::localized_format!("{v} {unit}", v = v, unit = crate::localization::text(unit)),
    );
    let combo = egui::ComboBox::from_id_salt(id).width(300.0).selected_text(shown).show_ui(ui, |ui| {
        ui.selectable_value(value, None, crate::localization::text("Device default"));
        for v in options {
            ui.selectable_value(value, Some(*v), crate::localized_format!("{v} {unit}", v = v, unit = crate::localization::text(unit)));
        }
    });
    combo.response.accessible_name(crate::localization::text(name));
}

/// What a MIDI message is, for the "last received" readout.
fn midi_event_text(e: &soundcraft_mix::LiveMidi) -> String {
    let ch = e.channel() + 1;
    match e.status & 0xF0 {
        0x90 if e.data2 > 0 => format!("note {} on, velocity {}, channel {ch}", soundcraft_midi::note_name(e.data1), e.data2),
        0x80 | 0x90 => format!("note {} off, channel {ch}", soundcraft_midi::note_name(e.data1)),
        0xA0 => format!("aftertouch {} on note {}, channel {ch}", e.data2, soundcraft_midi::note_name(e.data1)),
        0xB0 => format!("controller {} = {}, channel {ch}", e.data1, e.data2),
        0xC0 => format!("program {}, channel {ch}", u16::from(e.data1) + 1),
        0xD0 => format!("aftertouch {}, channel {ch}", e.data1),
        0xE0 => format!("pitch bend {}, channel {ch}", (i32::from(e.data2) << 7 | i32::from(e.data1)) - 8192),
        _ => format!("message {:#04x}", e.status),
    }
}

fn linear_timecode_input(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_model::linear_timecode_input::source;
    let session = app.engine.session();
    let original = source(session);
    let mut enabled = original.is_some();
    let mut channel = original.unwrap_or(1);
    let device_width = app.recorder.as_ref().map(|recorder| recorder.channels);
    let choices = device_width.and_then(|width| u16::try_from(width).ok()).unwrap_or(u16::MAX).max(channel);
    ui.checkbox(&mut enabled, crate::localization::text("Use Linear Timecode for Online Transport"));
    ui.horizontal(|ui| {
        let label = ui.label(crate::localization::text("LTC Input Channel"));
        ui.add_enabled(enabled, egui::DragValue::new(&mut channel).range(1..=choices)).labelled_by(label.id);
    });
    if enabled && device_width.is_some_and(|width| usize::from(channel) > width) {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localization::text("The selected LTC input channel is unavailable."));
    }
    if enabled && session.frame_rate.nominal() > 30 {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localization::text("LTC input supports timecode rates through 30 fps."));
    }
    let selected = enabled.then_some(channel);
    if selected != original {
        let _ = app.run("setup.linear_timecode_input", json!({"channel":selected}));
    }
}

fn midi_timecode_input(app: &mut SoundApp, ui: &mut egui::Ui) {
    let source = soundcraft_engine::cmd::midi_timecode_source(app.engine.session());
    let mut selected = source.map(str::to_owned);
    let mut changed = false;
    egui::ComboBox::from_label(crate::localization::text("MIDI Timecode Source"))
        .selected_text(source.unwrap_or(crate::localization::text("None")))
        .show_ui(ui, |ui| {
            changed |= ui.selectable_value(&mut selected, None, crate::localization::text("None")).changed();
            for port in app.midi_inputs.iter().flat_map(|inputs| inputs.ports()).filter(|port| port.open) {
                changed |= ui.selectable_value(&mut selected, Some(port.name.clone()), &port.name).changed();
            }
        });
    if changed {
        let _ = app.run("setup.midi_timecode_input", json!({"source": selected}));
    }
    let mut online = app.engine.session().edit.flag("options.transport_online");
    if ui.checkbox(&mut online, crate::localization::text("Transport Online")).changed() {
        let _ = app.run("options.transport_online", json!({"value": online}));
    }
    ui.horizontal(|ui| {
        let label = ui.label(crate::localization::text("Stable timecode before play (frames)"));
        let mut frames = soundcraft_engine::cmd::midi_timecode_lock_frames(app.engine.session());
        if ui.add(egui::DragValue::new(&mut frames).range(0..=u16::MAX)).labelled_by(label.id).changed() {
            let _ = app.run("setup.midi_timecode_stability", json!({"frames": frames}));
        }
    });
    ui.horizontal_wrapped(|ui| {
        let session = app.engine.session();
        let mut samples = soundcraft_engine::cmd::external_timecode_offset(session);
        let limit = session.sample_rate.samples(3600.0);
        let label = ui.label(crate::localization::text("External timecode offset (samples)"));
        if ui.add(egui::DragValue::new(&mut samples).range(-limit..=limit)).labelled_by(label.id).changed() {
            let _ = app.run("setup.external_timecode_offset", json!({"samples": samples}));
        }
    });
    ui.collapsing(crate::localization::text("External timecode span"), |ui| external_timecode_span_controls(app, ui));
    ui.collapsing(crate::localization::text("Timecode freewheel"), |ui| midi_timecode_freewheel_controls(app, ui));
    online_record_policy_control(app, ui);
}

fn online_record_policy_control(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_engine::cmd::{OnlineRecordPolicy, online_record_policy};
    let text = crate::localization::text;
    let current = online_record_policy(app.engine.session());
    let label = |mode| {
        text(match mode {
            OnlineRecordPolicy::Manual => "Start manually",
            OnlineRecordPolicy::AtLock => "Start when timecode locks",
            OnlineRecordPolicy::SelectedRange => "Record the selected range",
        })
    };
    egui::ComboBox::from_label(text("Online recording start")).selected_text(label(current)).show_ui(ui, |ui| {
        for mode in OnlineRecordPolicy::ALL {
            if ui.selectable_label(current == mode, label(mode)).clicked() && current != mode {
                let _ = app.run("setup.online_record_policy", json!({"mode":mode}));
            }
        }
    });
}

fn midi_timecode_freewheel_controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_engine::cmd::MidiTimecodeLoss;
    let text = crate::localization::text;
    let mut policy = soundcraft_engine::cmd::midi_timecode_freewheel(app.engine.session());
    ui.horizontal(|ui| {
        let label = ui.label(text("Freewheel gap (frames)"));
        let response = ui.add(egui::DragValue::new(&mut policy.frames).range(0..=240)).labelled_by(label.id);
        if response.changed() {
            let _ = app.run("setup.midi_timecode_freewheel", json!({"frames":policy.frames}));
        }
    });
    let label = |action| {
        text(match action {
            MidiTimecodeLoss::Stop => "Stop playback",
            MidiTimecodeLoss::Disengage => "Continue locally",
        })
    };
    egui::ComboBox::from_label(text("When timecode is lost")).selected_text(label(policy.on_loss)).show_ui(ui, |ui| {
        for action in [MidiTimecodeLoss::Stop, MidiTimecodeLoss::Disengage] {
            if ui.selectable_label(policy.on_loss == action, label(action)).clicked() && policy.on_loss != action {
                let _ = app.run("setup.midi_timecode_freewheel", json!({"on_loss":action}));
            }
        }
    });
}

fn external_timecode_span_controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    #[derive(Clone)]
    struct Draft {
        saved: Option<[String; 2]>,
        bounds: [String; 2],
    }
    let session = app.engine.session();
    let saved = soundcraft_engine::cmd::external_timecode_span(session).map(|span| span.labels(session.frame_rate));
    let id = ui.make_persistent_id("external_timecode_span");
    let mut draft = ui
        .data(|data| data.get_temp::<Draft>(id))
        .filter(|draft| draft.saved == saved)
        .unwrap_or_else(|| Draft { saved: saved.clone(), bounds: saved.clone().unwrap_or_default() });
    let text = crate::localization::text;
    ui.horizontal_wrapped(|ui| {
        for (field, label) in draft.bounds.iter_mut().zip(["Earliest external timecode", "Latest external timecode"]) {
            let label = ui.label(text(label));
            ui.add(egui::TextEdit::singleline(field).desired_width(110.0).hint_text("HH:MM:SS:FF")).labelled_by(label.id);
        }
    });
    ui.horizontal(|ui| {
        if ui.button(text("Apply timecode span")).clicked() {
            let _ = app.run("setup.external_timecode_span", json!({"start":draft.bounds[0],"end":draft.bounds[1]}));
        }
        if ui.add_enabled(saved.is_some(), egui::Button::new(text("Clear timecode span"))).clicked() {
            let _ = app.run("setup.external_timecode_span", json!({"start":null,"end":null}));
        }
    });
    ui.data_mut(|data| data.insert_temp(id, draft));
}

fn midi_machine_control(app: &mut SoundApp, ui: &mut egui::Ui) {
    let (source, mut device_id) = soundcraft_engine::cmd::midi_machine_control(app.engine.session());
    let mut selected = source.map(str::to_owned);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let label = crate::localization::text("Machine Control Source");
        egui::ComboBox::from_label(label).selected_text(source.unwrap_or(crate::localization::text("None"))).show_ui(ui, |ui| {
            changed |= ui.selectable_value(&mut selected, None, crate::localization::text("None")).changed();
            for port in app.midi_inputs.iter().flat_map(|inputs| inputs.ports()).filter(|port| port.open) {
                changed |= ui.selectable_value(&mut selected, Some(port.name.clone()), &port.name).changed();
            }
        });
        let device = ui.label(crate::localization::text("Machine Control Device ID"));
        changed |= ui.add(egui::DragValue::new(&mut device_id).range(0..=127)).labelled_by(device.id).changed();
    });
    if changed {
        let _ = app.run("setup.midi_machine_control", json!({"source": selected, "device_id": device_id}));
    }
}

fn midi_surface(app: &mut SoundApp, ui: &mut egui::Ui) {
    let surfaces = soundcraft_engine::cmd::midi_surfaces(app.engine.session());
    let picked = ui.scope_id().with("midi_surface_selected");
    let mut surface = ui.data(|d| d.get_temp::<usize>(picked)).unwrap_or(0).min(surfaces.len().saturating_sub(1));
    if surfaces.len() > 1 {
        let selected = surfaces.get(surface);
        let text =
            selected.map_or_else(|| crate::localization::text("None").to_owned(), |surface| format!("{} · {}", surface.source, surface.channel));
        egui::ComboBox::from_label(crate::localization::text("Surface")).selected_text(text).show_ui(ui, |ui| {
            for (index, binding) in surfaces.iter().enumerate() {
                if ui.selectable_value(&mut surface, index, format!("{} · {}", binding.source, binding.channel)).changed() {
                    ui.data_mut(|d| d.insert_temp(picked, surface));
                }
            }
        });
    }
    let current = surfaces.get(surface);
    let (source, mut channel) = current
        .map(|surface| (Some(surface.source.as_str()), surface.channel))
        .unwrap_or_else(|| soundcraft_engine::cmd::midi_surface(app.engine.session()));
    let mut mapping = current.map_or_else(|| "faders".into(), |surface| surface.mapping.clone());
    let (mut first_strip, mut strips) = current.map_or((0, 8), |surface| (surface.first_strip, surface.strips));
    let mut selected = source.map(str::to_owned);
    let mut feedback_port = current.and_then(|binding| binding.feedback_port.clone());
    let mut added = None;
    let mut bank = None;
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_label(crate::localization::text("Control Surface Source"))
            .selected_text(source.unwrap_or(crate::localization::text("None")))
            .show_ui(ui, |ui| {
                changed |= ui.selectable_value(&mut selected, None, crate::localization::text("None")).changed();
                for port in app.midi_inputs.iter().flat_map(|inputs| inputs.ports()).filter(|port| port.open) {
                    changed |= ui.selectable_value(&mut selected, Some(port.name.clone()), &port.name).changed();
                }
            });
        let label = ui.label(crate::localization::text("Control Surface Channel"));
        changed |= ui.add(egui::DragValue::new(&mut channel).range(1..=16)).labelled_by(label.id).changed();
        let mapping_label = ui.label(crate::localization::text("Control Surface Mapping"));
        egui::ComboBox::from_id_salt("midi_surface_mapping")
            .selected_text(crate::localization::text(if mapping == "pan" { "Pan" } else { "Volume" }))
            .show_ui(ui, |ui| {
                for id in soundcraft_engine::cmd::MIDI_SURFACE_MAPPINGS {
                    let name = if id == "pan" { "Pan" } else { "Volume" };
                    changed |= ui.selectable_value(&mut mapping, id.to_owned(), crate::localization::text(name)).changed();
                }
            })
            .response
            .labelled_by(mapping_label.id);
        let feedback_label = crate::localization::text("Surface Feedback Output");
        let feedback_caption = feedback_port.as_deref().unwrap_or_else(|| crate::localization::text("None")).to_owned();
        let ports = midi_output_destinations(ui);
        egui::ComboBox::from_label(feedback_label)
            .selected_text(feedback_caption)
            .show_ui(ui, |ui| {
                changed |= ui.selectable_value(&mut feedback_port, None, crate::localization::text("None")).changed();
                for port in ports.iter() {
                    changed |= ui.selectable_value(&mut feedback_port, Some(port.clone()), port).changed();
                }
            })
            .response
            .accessible_name(feedback_label);
        let first_label = ui.label(crate::localization::text("First Strip"));
        changed |= ui.add(egui::DragValue::new(&mut first_strip).range(0..=120)).labelled_by(first_label.id).changed();
        let strips_label = ui.label(crate::localization::text("Strips"));
        changed |= ui.add(egui::DragValue::new(&mut strips).range(1..=8)).labelled_by(strips_label.id).changed();
        let max_first = 128u8.saturating_sub(strips);
        if first_strip > max_first {
            first_strip = max_first;
            changed = true;
        }
        let open_ports: Vec<String> = app
            .midi_inputs
            .iter()
            .flat_map(|inputs| inputs.ports())
            .filter(|port| port.open && !surfaces.iter().any(|surface| surface.source == port.name))
            .map(|port| port.name.clone())
            .collect();
        if !open_ports.is_empty() {
            egui::ComboBox::from_id_salt("midi_surface_add").selected_text(crate::localization::text("Add Surface")).show_ui(ui, |ui| {
                for port in open_ports {
                    if ui.selectable_label(false, &port).clicked() {
                        added = Some(port);
                    }
                }
            });
        }
        if current.is_some() {
            if ui.button(crate::localization::text("Bank Previous")).clicked() {
                bank = Some("previous");
            }
            if ui.button(crate::localization::text("Bank Next")).clicked() {
                bank = Some("next");
            }
        }
    });
    let mut fill = app.engine.session().edit.flag("options.surface_bank_fill");
    if ui.checkbox(&mut fill, crate::localization::text("Always Fill Channel Strips when Banking")).changed() {
        let _ = app.run("options.surface_bank_fill", json!({"value": fill}));
    }
    ui.label(crate::localization::text("CC 16–23 control the first eight track faders. Notes 60 and 61 play and stop."));
    if let Some(surface) = current {
        let session = app.engine.session();
        let names: Vec<String> = (0..surface.strips)
            .filter_map(|strip| soundcraft_engine::cmd::surface_fader_track(session, surface, strip))
            .filter_map(|track| session.track(track).map(|track| track.name.clone()))
            .collect();
        let mapping = if names.is_empty() {
            crate::localization::text("Bank: no tracks").to_owned()
        } else {
            crate::localized_format!("Bank: {}", names.join(" · "))
        };
        ui.label(mapping);
    }
    if let Some(port) = &feedback_port
        && let Some(error) = app.surface_feedback_error(port)
    {
        let label = crate::localized_format!("Surface feedback unavailable: {}", error);
        ui.label(&label).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &label));
    }
    if let Some(direction) = bank {
        let _ = app.run("setup.midi_surface_bank", json!({"source": current.map(|surface| surface.source.clone()), "direction": direction}));
    } else if let Some(source) = added {
        // Bind another port to its own strip range so several surfaces can share the session.
        let mut list = surfaces.clone();
        let first_strip = list.iter().map(|surface| surface.first_strip.saturating_add(surface.strips)).max().unwrap_or(0);
        list.push(soundcraft_engine::cmd::MidiSurfaceBinding {
            source,
            channel: 1,
            first_strip,
            strips: 8,
            mapping: "faders".into(),
            bank_fill: false,
            feedback_port: None,
        });
        let _ = app.run("setup.midi_surface", json!({"surfaces": list}));
    } else if changed {
        // Edit the selected binding in place and send the whole list back, so every surface keeps
        // its own port pair, chart and strip range.
        let mut list = surfaces.clone();
        match selected {
            Some(source) => {
                let binding = soundcraft_engine::cmd::MidiSurfaceBinding {
                    source,
                    channel,
                    first_strip,
                    strips,
                    mapping,
                    bank_fill: current.is_some_and(|binding| binding.bank_fill),
                    feedback_port,
                };
                if let Some(existing) = list.get_mut(surface) {
                    *existing = binding;
                } else {
                    list.push(binding);
                }
            }
            None if current.is_some() => {
                list.remove(surface);
            }
            None => {}
        }
        let _ = app.run("setup.midi_surface", json!({"surfaces": list}));
    }
}

/// The MIDI inputs of Setup › Playback Engine: every input port with a switch, and on request what
/// arrives from it, to see that a keyboard gets through.
fn midi_inputs(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.strong("MIDI inputs");
    let Some(m) = &app.midi_inputs else {
        ui.weak("No audio engine, so MIDI devices are not opened.");
        return;
    };
    if let Some(e) = m.error() {
        ui.colored_label(ui.visuals().warn_fg_color, e);
        return;
    }
    let ports = m.ports().to_vec();
    if ports.is_empty() {
        ui.weak("No MIDI input device found. Plug one in: it shows up here by itself.");
    }
    // Per port name: whether its debug readout is shown, and the last message seen from it.
    let debug_id = egui::Id::unique("playback-engine-midi-debug");
    let mut debug: std::collections::BTreeMap<String, (bool, Option<String>)> = ui.data(|d| d.get_temp(debug_id)).unwrap_or_default();
    let (count, last) = m.feed().activity();
    let dropped = m.feed().dropped();
    if dropped > 0 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!("{dropped} MIDI event(s) arrived faster than they could be played and were dropped; held notes of that device were released."),
        );
    }
    if let Some(e) = last
        && let Some(from) = m.feed().ports().name(e.port)
    {
        debug.entry(from.to_string()).or_default().1 = Some(format!("{} (message {count} of all devices)", midi_event_text(&e)));
    }
    let mut toggle = None;
    egui::Grid::new("pe-midi").num_columns(3).show(ui, |ui| {
        for p in &ports {
            let mut on = p.enabled;
            if crate::widgets::checkbox(ui, &mut on, &p.name).on_hover_text("Play and record from this device").changed() {
                toggle = Some((p.name.clone(), on));
            }
            match (p.enabled, p.open) {
                (false, _) => ui.weak("off"),
                (true, true) => ui.label("connected"),
                (true, false) => ui.colored_label(ui.visuals().warn_fg_color, "could not be opened"),
            };
            let shown = &mut debug.entry(p.name.clone()).or_default().0;
            if ui.selectable_label(*shown, "Test").on_hover_text("Show what arrives from this device").clicked() {
                *shown = !*shown;
            }
            ui.end_row();
        }
    });
    if let Some((name, on)) = toggle {
        app.set_midi_input_enabled(&name, on);
    }
    for p in &ports {
        let Some((true, seen)) = debug.get(&p.name) else { continue };
        ui.separator();
        ui.label(&p.name);
        ui.weak(format!("Enabled: {}, open: {}", if p.enabled { "yes" } else { "no" }, if p.open { "yes" } else { "no" }));
        ui.weak(match seen {
            Some(text) => format!("Last received: {text}"),
            None => "Last received: nothing yet".to_string(),
        });
        // Keep the readout live while it is shown.
        ui.ctx().request_repaint_after_secs(0.1);
    }
    ui.data_mut(|d| d.insert_temp(debug_id, debug));
}

fn midi_output_destinations(ui: &egui::Ui) -> Arc<Vec<String>> {
    let ports_id = egui::Id::unique("midi_beat_clock_destinations");
    ui.ctx().data(|data| data.get_temp::<Arc<Vec<String>>>(ports_id)).unwrap_or_else(|| {
        let ports = Arc::new(soundcraft_playback::beat_clock::destinations());
        ui.ctx().data_mut(|data| data.insert_temp(ports_id, Arc::clone(&ports)));
        ports
    })
}

fn linear_timecode_output(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_model::linear_timecode::{destination, supported};
    let session = app.engine.session();
    let original = destination(session);
    let device_channels = app.player.as_ref().filter(|player| !player.silent).map_or(0, |player| player.device_channels);
    let caption = original.map_or_else(
        || crate::localization::text("None").to_string(),
        |channel| crate::localized_format!("Hardware Output {channel}", channel = channel),
    );
    let mut selected = original;
    ui.horizontal(|ui| {
        let label = ui.label(crate::localization::text("LTC Output Channel"));
        egui::ComboBox::from_id_salt("ltc-output-channel")
            .selected_text(caption)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, crate::localization::text("None"));
                for channel in 1..=device_channels {
                    ui.selectable_value(&mut selected, Some(channel), crate::localized_format!("Hardware Output {channel}", channel = channel));
                }
            })
            .response
            .labelled_by(label.id);
    });
    if selected.is_some_and(|channel| channel > device_channels) {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localization::text("The selected LTC output channel is unavailable."));
    }
    if selected.is_some() && !supported(session.frame_rate) {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localization::text("LTC supports timecode rates through 30 fps."));
    }
    ui.weak(crate::localization::text("Reserves the hardware channel during playback."));
    if selected != original {
        let _ = app.run("setup.linear_timecode_output", json!({"channel":selected}));
    }
}

fn midi_timecode_output(app: &mut SoundApp, ui: &mut egui::Ui) {
    let session = app.engine.session();
    let original = soundcraft_playback::timecode_output::destination(session);
    let mut selected = original.map(str::to_owned);
    let ports = midi_output_destinations(ui);
    let mut changed = false;
    egui::ComboBox::from_label(crate::localization::text("MIDI Timecode Destination"))
        .selected_text(original.unwrap_or(crate::localization::text("None")))
        .show_ui(ui, |ui| {
            changed |= ui.selectable_value(&mut selected, None, crate::localization::text("None")).changed();
            for port in ports.iter() {
                changed |= ui.selectable_value(&mut selected, Some(port.clone()), port).changed();
            }
        });
    if selected.is_some() && !soundcraft_playback::timecode_output::supported(session.frame_rate) {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localization::text("MIDI Timecode output supports 24, 25, 29.97 Drop, and 30 fps."));
    }
    if let Some(error) = app.player.as_ref().and_then(|player| player.midi_timecode_output_error()) {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localized_format!("MIDI Timecode output: {error}", error = error));
    }
    if changed {
        let _ = app.run("setup.midi_timecode_output", json!({"destination": selected}));
    }
}

#[derive(Clone)]
struct ClockDestinationsDraft {
    saved_enabled: bool,
    saved: Vec<soundcraft_playback::beat_clock::ClockDestination>,
    enabled: bool,
    rows: [(String, i64); 4],
}

fn midi_beat_clock(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_playback::beat_clock::{configured_clock_destinations, settings};
    let session = app.engine.session();
    let (enabled, _, _) = settings(session);
    let saved = configured_clock_destinations(session);
    let id = egui::Id::unique(("midi-clock-rows", app.doc_epoch));
    let mut draft = ui
        .ctx()
        .data(|data| data.get_temp::<ClockDestinationsDraft>(id))
        .filter(|prior| prior.saved == saved && prior.saved_enabled == enabled)
        .unwrap_or_else(|| ClockDestinationsDraft {
            saved_enabled: enabled,
            enabled,
            rows: std::array::from_fn(|index| saved.get(index).map_or_else(Default::default, |row| (row.destination.clone(), row.offset))),
            saved,
        });
    let ports = midi_output_destinations(ui);
    let text = crate::localization::text;
    ui.checkbox(&mut draft.enabled, text("Send MIDI Beat Clock"));
    egui::Grid::new(id).striped(true).show(ui, |ui| {
        for (index, (name, offset)) in draft.rows.iter_mut().enumerate() {
            let label = ui.label(crate::localized_format!("Beat Clock Destination {}", index + 1));
            ui.add(egui::TextEdit::singleline(name).desired_width(145.0).char_limit(256)).labelled_by(label.id);
            let port_label = crate::localized_format!("Available MIDI Outputs for Clock {}", index + 1);
            egui::ComboBox::from_id_salt(("clock-port", index))
                .selected_text(text("Available MIDI Outputs"))
                .show_ui(ui, |ui| {
                    for port in ports.iter() {
                        ui.selectable_value(name, port.clone(), port);
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), &port_label));
            let label = ui.label(crate::localized_format!("Beat Clock Offset {} (samples)", index + 1));
            ui.add(egui::DragValue::new(offset).range(-10_000_000..=10_000_000)).labelled_by(label.id);
            ui.end_row();
        }
    });
    ui.label(text("For a local virtual MIDI receiver, enter loop-midi:PORT."));
    if let Some(error) = app.player.as_ref().and_then(|player| player.midi_beat_clock_error()) {
        ui.colored_label(ui.visuals().warn_fg_color, crate::localized_format!("MIDI Beat Clock output: {error}", error = error));
    }
    let destinations = draft
        .rows
        .iter()
        .filter_map(|(name, offset)| {
            let name = name.trim();
            (!name.is_empty()).then(|| soundcraft_playback::beat_clock::ClockDestination { destination: name.to_string(), offset: *offset })
        })
        .collect::<Vec<_>>();
    let changed = draft.enabled != draft.saved_enabled || destinations != draft.saved;
    if ui.add_enabled(changed, egui::Button::new(text("Apply Beat Clock Routes"))).clicked() {
        let destinations = destinations.iter().map(|entry| json!({"destination":entry.destination,"offset":entry.offset})).collect::<Vec<_>>();
        let _ = app.run("setup.midi_beat_clock", json!({"enabled":draft.enabled,"destinations":destinations}));
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, draft));
}

/// What the Playback Engine says when a change made elsewhere replaced its unapplied edits.
const REPLACED_EDITS: &str = "The audio settings were changed outside this window; your unapplied changes were replaced.";

/// Drop the replacement notice from the status line when it is still this notice, so a later edit
/// or closing the window does not leave it there. Leave any other status message alone.
fn clear_replaced_edits_status(app: &mut SoundApp) {
    if app.ui.status == crate::localization::text(REPLACED_EDITS) {
        app.ui.status.clear();
    }
}

fn tracking_dsp_controls(app: &mut SoundApp, ui: &mut Ui) {
    use crate::localization::{error_text, text};
    use soundcraft_mix::tracking_dsp::Status;
    use soundcraft_model::tracking_dsp as policy;

    ui.collapsing(text("Tracking DSP"), |ui| {
        let session = app.engine.session_arc();
        let mut enabled = session.edit.flag(policy::ENABLED);
        if ui.checkbox(&mut enabled, text("Request DSP for Armed or Monitored Tracks")).changed()
            && let Err(error) = app.run("setup.tracking_dsp", json!({"enabled":enabled}))
        {
            app.ui.status = error_text(&error);
        }
        let available = app.player.as_ref().is_some_and(soundcraft_playback::Player::tracking_dsp_available);
        let status = text(match (enabled, available) {
            (false, _) => "Tracking DSP is off. Tracks use host processing.",
            (true, false) => "No tracking DSP backend is available. Tracks use host processing.",
            (true, true) => "The tracking DSP backend is available.",
        });
        let result = ui.label(status);
        result.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(result.id, |node| node.set_live(egui::accesskit::Live::Polite));
        let selected = app.engine.header_tracks();
        if let [id] = selected.as_slice()
            && let Some(track) = session.track(*id).filter(|track| track.kind.is_audio_path())
        {
            let mut host = policy::pinned(&session, *id);
            let label = crate::localized_format!("Keep {track} on Host Processing", track = &track.name);
            if ui.checkbox(&mut host, label).changed()
                && let Err(error) = app.run("mix.tracking_dsp_host", json!({"track":id,"host":host}))
            {
                app.ui.status = error_text(&error);
            }
            let state = if host {
                Status::HostPinned
            } else if !enabled {
                Status::Host
            } else if !available {
                if policy::requested(&session, track) { Status::Unavailable } else { Status::Host }
            } else {
                app.meter_snapshot.tracks.get(id).map_or(Status::Host, |meter| meter.tracking_dsp)
            };
            let state = text(match state {
                Status::Host => "Host processing",
                Status::HostPinned => "Host processing (kept on host)",
                Status::Unavailable => "Host processing (DSP unavailable)",
                Status::NoCompatibleInsert => "Host processing (no prepared DSP insert)",
                Status::Active => "Tracking DSP active",
                Status::Inherited => "Tracking DSP inherited from upstream",
                Status::CapacityUnavailable => "Tracking DSP capacity unavailable",
            });
            ui.label(crate::localized_format!("{track} · {state}", track = &track.name, state = state));
        }
    });
}

/// Setup › Playback Engine / Hardware: choose the audio system, devices, rate and buffer size.
pub fn playback_engine(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_playback_engine;
    // The window's unapplied edits, with the choice they started from. A choice changed elsewhere
    // (`ui.audio_device`, `setup.playback_engine`) replaces them, so the window never shows, or
    // applies, an earlier choice. A reconnect reopens the same choice and leaves them alone.
    let draft_id = egui::Id::unique("audio_draft");
    // Set while the window shows a choice made elsewhere that replaced its unapplied edits.
    let replaced_id = egui::Id::unique("audio_draft_replaced");
    if !open {
        // Closed from the menu or by command: unapplied edits go, as with the close button.
        clear_replaced_edits_status(app);
        ctx.data_mut(|d| {
            d.remove_temp::<(AudioConfig, AudioConfig)>(draft_id);
            d.remove_temp::<bool>(replaced_id);
        });
        return;
    }
    // Pro Tools' Playback Engine is modal, so nothing else changes the device under its edits
    // (Reference Guide p. 109). This window is not: a change made elsewhere wins, and when it
    // replaces unapplied edits the window and the status line say so.
    let mut draft = match ctx.data(|d| d.get_temp::<(AudioConfig, AudioConfig)>(draft_id)) {
        Some((from, draft)) if from == app.ui.audio => draft,
        Some((from, draft)) => {
            if draft != from && draft != app.ui.audio {
                let note = crate::localization::text(REPLACED_EDITS);
                app.ui.status = note.to_string();
                ctx.data_mut(|d| d.insert_temp(replaced_id, true));
            }
            app.ui.audio.clone()
        }
        None => app.ui.audio.clone(),
    };
    let mut refresh = false;
    let mut apply = false;
    let systems = audio_systems(ctx, false);
    win(ctx, &mut open, "Playback Engine", vec2(460.0, 360.0), |ui| {
        let t = Tokens::current();
        egui::Grid::new("pe").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
            let system_label = ui.label(crate::localization::text("Audio system"));
            let def = systems.iter().find(|s| s.is_default).map_or("none".to_string(), |s| s.name.clone());
            let shown = draft.system.clone().unwrap_or_else(|| crate::localized_format!("Default ({default})", default = def));
            let system = egui::ComboBox::from_id_salt("pe-system").width(300.0).selected_text(shown).show_ui(ui, |ui| {
                let before = draft.system.clone();
                ui.selectable_value(&mut draft.system, None, crate::localized_format!("Default ({default})", default = def));
                for s in systems.iter() {
                    ui.selectable_value(&mut draft.system, Some(s.name.clone()), &s.name);
                }
                if draft.system != before {
                    // Device names belong to a system.
                    draft.output = None;
                    draft.input = None;
                    draft.aux_input = None;
                    draft.aux_output = None;
                }
            });
            system.response.labelled_by(system_label.id);
            ui.end_row();
            let sys = chosen_system(&systems, &draft);
            ui.label(crate::localization::text("Output device"));
            device_combo(ui, "pe-out", "Output device", &mut draft.output, sys.map_or(&[][..], |s| &s.outputs));
            ui.end_row();
            ui.label(crate::localization::text("Input device"));
            device_combo(ui, "pe-in", "Input device", &mut draft.input, sys.map_or(&[][..], |s| &s.inputs));
            ui.end_row();
            auxiliary_device_combo(
                ui,
                "pe-aux-in",
                "Auxiliary input device",
                &mut draft.aux_input,
                sys.map_or(&[][..], |s| &s.inputs),
                draft.input.as_deref(),
            );
            ui.end_row();
            auxiliary_device_combo(
                ui,
                "pe-aux-out",
                "Auxiliary output device",
                &mut draft.aux_output,
                sys.map_or(&[][..], |s| &s.outputs),
                draft.output.as_deref(),
            );
            ui.end_row();
            let out = sys.and_then(|s| chosen_device(&s.outputs, draft.output.as_deref()));
            ui.label(crate::localization::text("Sample rate"));
            number_combo(ui, "pe-rate", "Sample rate", &mut draft.sample_rate, out.map_or(&[][..], |d| &d.sample_rates), "Hz");
            ui.end_row();
            ui.label(crate::localization::text("Buffer size"));
            // The combo lists standard power-of-two sizes. `setup.playback_engine` does not round
            // onto this list: it keeps any integer 16..=8192, the same as `ui.audio_device`.
            let buffers = out.map(DeviceInfo::buffer_sizes).unwrap_or_else(|| soundcraft_playback::devices::STANDARD_BUFFERS.to_vec());
            number_combo(ui, "pe-buffer", "Buffer size", &mut draft.buffer_size, &buffers, "samples");
            ui.end_row();
        });
        tracking_dsp_controls(app, ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(crate::localization::text("Refresh devices")).clicked() {
                refresh = true;
            }
            let changed = draft != app.ui.audio;
            if ui
                .add_enabled(changed, egui::Button::new(crate::localization::text("Apply")))
                .on_hover_text(crate::localization::text("Reopen the audio devices with these settings"))
                .clicked()
            {
                apply = true;
            }
            if changed && ui.button(crate::localization::text("Revert")).clicked() {
                draft = app.ui.audio.clone();
            }
        });
        if draft != app.ui.audio {
            // A new edit: the replaced ones are no longer the news.
            ui.ctx().data_mut(|d| d.remove_temp::<bool>(replaced_id));
            clear_replaced_edits_status(app);
        } else if ui.ctx().data(|d| d.get_temp::<bool>(replaced_id)).unwrap_or(false) {
            ui.label(egui::RichText::new(crate::localization::text(REPLACED_EDITS)).color(ui.visuals().warn_fg_color));
        }
        ui.separator();
        egui::Grid::new("pe-state").num_columns(2).show(ui, |ui| {
            ui.label(crate::localization::text("Output"));
            ui.label(app.player.as_ref().map_or(crate::localization::text("none").to_string(), |p| {
                if p.silent {
                    crate::localization::text("no device (silent clock)").to_string()
                } else {
                    let buf = p
                        .device_buffer
                        .map_or(crate::localization::text("default buffer").to_string(), |b| crate::localized_format!("{} samples", b));
                    crate::localized_format!("{} · {} Hz · {} ch · {}", p.device_name, p.device_rate, p.device_channels, buf)
                }
            }));
            ui.end_row();
            if let Some(note) = buffer_note(app) {
                ui.label("");
                ui.label(egui::RichText::new(buffer_note_text(note)).color(ui.visuals().warn_fg_color));
                ui.end_row();
            }
            ui.label(crate::localization::text("Input"));
            ui.label(app.recorder.as_ref().map_or(crate::localization::text("opened on first record or monitor").to_string(), |r| {
                crate::localized_format!("{} · {} Hz · {} ch", r.device_name, r.sample_rate, r.channels)
            }));
            ui.end_row();
            if app.ui.audio.aux_input.is_some() {
                auxiliary_status(ui, "Auxiliary input device", app.recorder.as_ref().map(|recorder| recorder.auxiliary_input()));
            }
            if app.ui.audio.aux_output.is_some() {
                auxiliary_status(ui, "Auxiliary output device", app.player.as_ref().map(|player| player.auxiliary_output()));
            }
            ui.label(crate::localization::text("Session rate"));
            let sr = app.engine.session().sample_rate.hz();
            let note = app
                .player
                .as_ref()
                .filter(|p| !p.silent && p.device_rate != sr)
                .map_or(String::new(), |_| crate::localization::text(" (resampled to the device rate)").to_string());
            ui.label(crate::localized_format!("{sr} Hz{note}", sr = sr, note = note));
            ui.end_row();
        });
        ui.label(
            egui::RichText::new(crate::localization::text("The mix runs in 512-sample blocks; the buffer size sets the device's own latency."))
                .small()
                .color(t.text_dim),
        );
        let mut dc = app.engine.session().edit.delay_compensation;
        if crate::widgets::checkbox(ui, &mut dc, crate::localization::text("Delay compensation")).changed() {
            let _ = app.run("options.delay_compensation", json!({"value": dc}));
        }
        clock_override(app, ui);
        #[cfg(target_os = "linux")]
        crate::sample_clock::controls(app, ui);
        if (app.ui.audio.aux_input.is_some() || app.ui.audio.aux_output.is_some())
            && ui
                .add_enabled(!app.engine.transport.recording, egui::Button::new(crate::localization::text("Create Auxiliary Audio Routes")))
                .clicked()
        {
            let mut params = serde_json::Map::new();
            if let Some(input) = &app.ui.audio.aux_input {
                params.insert("input".into(), json!(input));
            }
            if let Some(output) = &app.ui.audio.aux_output {
                params.insert("output".into(), json!(output));
            }
            let _ = app.run("setup.io_auxiliary_routes", serde_json::Value::Object(params));
        }
        if ui.button(crate::localization::text("Reconnect audio device")).clicked() {
            app.reconnect_audio();
        }
        ui.separator();
        midi_beat_clock(app, ui);
        ui.separator();
        midi_inputs(app, ui);
        ui.separator();
        ui.strong(crate::localization::text("MIDI Machine Control"));
        midi_machine_control(app, ui);
        machine_output::show(app, ui);
        ui.separator();
        midi_surface(app, ui);
        #[cfg(not(target_arch = "wasm32"))]
        crate::network_surface::controls(app, ui);
        ui.separator();
        midi_timecode_input(app, ui);
        ui.collapsing(crate::localization::text("Linear Timecode Input"), |ui| linear_timecode_input(app, ui));
        midi_timecode_output(app, ui);
        ui.collapsing(crate::localization::text("Linear Timecode Output"), |ui| linear_timecode_output(app, ui));
        ui.collapsing(crate::localization::text("External deck"), |ui| deck::show(app, ui));
    });
    if refresh {
        audio_systems(ctx, true);
    }
    if apply && let Err(e) = app.apply_audio_config(draft.clone()) {
        app.ui.status = e;
    }
    if open {
        ctx.data_mut(|d| d.insert_temp(draft_id, (app.ui.audio.clone(), draft)));
    } else {
        // Closing discards unapplied edits and the device list (re-read on the next open).
        clear_replaced_edits_status(app);
        ctx.data_mut(|d| {
            d.remove_temp::<(AudioConfig, AudioConfig)>(draft_id);
            d.remove_temp::<bool>(replaced_id);
            d.remove_temp::<Arc<Vec<AudioSystem>>>(egui::Id::unique("audio_systems"));
            d.remove_temp::<Arc<Vec<String>>>(egui::Id::unique("midi_beat_clock_destinations"));
        });
    }
    app.ui.show_playback_engine = open;
}

fn clock_override(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_model::clock_override::ClockOverride;
    let text = crate::localization::text;
    let mut control = ClockOverride::of(&app.engine.session().edit);
    if ui.checkbox(&mut control.enabled, text("Override local playback clock")).changed() {
        let _ = app.run("setup.clock_override", json!({"enabled":control.enabled}));
    }
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Local clock speed ratio"));
        let value = egui::DragValue::new(&mut control.ratio).range(ClockOverride::LIMITS).speed(0.001).fixed_decimals(5);
        if ui.add(value).labelled_by(label.id).changed() {
            let _ = app.run("setup.clock_override", json!({"ratio":control.ratio}));
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn playback_engine_clock_override_changes_native_pcm_and_preserves_the_bypassed_ratio() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
    use std::sync::Arc;

    let mut engine = crate::Engine::default();
    let session = engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    // Original generated marker at half a second of project time.
    let mut pcm = vec![0.0; 48_000];
    pcm[24_000..24_032].fill(0.8);
    let source = SourceId(1);
    session.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm] })));
    let clip = session.new_clip_id();
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, "Clock cue", source, 0, 0, 48_000));
    let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
    let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
    app.ui.show_playback_engine = true;
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(vec2(1100.0, 850.0))
        .build_ui_state(|ui, app| playback_engine(app, ui.ctx()), app);
    let ratio = 1.03125;
    h.state_mut().run("setup.clock_override", json!({"ratio":ratio})).unwrap();
    h.run_steps(3);
    for (enabled, expected) in [(true, 24_000.0 / ratio), (false, 24_000.0)] {
        h.get_by_role_and_label(egui::Role::CheckBox, "Override local playback clock").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        let app = h.state_mut();
        let setting = app.run("setup.clock_override", json!({})).unwrap();
        assert_eq!(setting["enabled"], enabled);
        assert_eq!(setting["ratio"], ratio);
        app.run("edit.select", json!({"start":0})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.0);
        let mut audio = vec![0.0; 25_000 * 2];
        callback(&mut audio);
        let cue = audio.chunks_exact(2).position(|frame| frame[0].abs() > 0.25).unwrap();
        assert!((cue as f64 - expected).abs() <= 2.0);
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        callback(&mut [0.0; 128]);
    }
}

/// `ui.audio_device`: `{list?: bool}` returns the audio systems and their devices;
/// `{system?, output?, input?, sample_rate?, buffer_size?}` (a `null` value means "default") sets
/// the choice and reopens the devices. Always returns the choice, the open device (with the
/// driver's `buffer_range`, null when it reports none, and `buffer_running`, the size the stream
/// reports it runs at) and a `buffer_note` when the device does not run at the chosen buffer size.
pub fn audio_device_command(app: &mut SoundApp, p: &serde_json::Value) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    let mut changed = false;
    let mut cfg = app.ui.audio.clone();
    for (key, slot) in [
        ("system", &mut cfg.system),
        ("output", &mut cfg.output),
        ("input", &mut cfg.input),
        ("aux_input", &mut cfg.aux_input),
        ("aux_output", &mut cfg.aux_output),
    ] {
        if let Some(v) = p.get(key) {
            *slot = v.as_str().map(str::to_string).filter(|s| !s.is_empty());
            changed = true;
        }
    }
    for (key, slot, range) in [("sample_rate", &mut cfg.sample_rate, 8_000..=768_000u64), ("buffer_size", &mut cfg.buffer_size, 16..=8192u64)] {
        if let Some(v) = p.get(key) {
            *slot = match v {
                Value::Null => None,
                v => Some(v.as_u64().filter(|n| range.contains(n)).ok_or_else(|| format!("`{key}` must be a number in {range:?} or null"))? as u32),
            };
            changed = true;
        }
    }
    if changed {
        app.apply_audio_config(cfg)?;
    }
    let device = app.player.as_ref().map(|pl| {
        let range = pl.device_buffer_range.map(|(min, max)| json!({"min": min, "max": max}));
        json!({"name": pl.device_name, "sample_rate": pl.device_rate, "channels": pl.device_channels, "buffer_size": pl.device_buffer, "buffer_range": range, "buffer_running": pl.device_buffer_running, "silent": pl.silent})
    });
    let mut out = json!({"config": app.ui.audio, "device": device, "buffer_note": buffer_note(app).map(|n| n.english())});
    let report_aux = |state: Option<Result<Option<&str>, String>>| match state {
        Some(Ok(Some(name))) => json!({"device":name,"first_channel":soundcraft_playback::AUX_FIRST,"channels":2}),
        Some(Err(error)) => json!({"error":error}),
        _ => serde_json::Value::Null,
    };
    out["auxiliary_input"] = report_aux(app.recorder.as_ref().map(|recorder| recorder.auxiliary_input()));
    out["auxiliary_output"] = report_aux(app.player.as_ref().map(|player| player.auxiliary_output()));
    if p.get("list").and_then(Value::as_bool).unwrap_or(false) {
        out["systems"] = json!(soundcraft_playback::devices::audio_systems());
    }
    Ok(out)
}

/// Why the open output does not run at the chosen buffer, when it does not (#1757).
fn buffer_note(app: &SoundApp) -> Option<soundcraft_playback::devices::BufferNote> {
    let player = app.player.as_ref().filter(|p| !p.silent)?;
    soundcraft_playback::devices::buffer_note(
        app.ui.audio.buffer_size,
        player.device_buffer,
        player.device_buffer_range,
        player.device_buffer_running,
    )
}

/// The window's wording of a [`soundcraft_playback::devices::BufferNote`].
fn buffer_note_text(note: soundcraft_playback::devices::BufferNote) -> String {
    use soundcraft_playback::devices::BufferNote;
    match note {
        BufferNote::OutsideRange { min, max, .. } if min == max => crate::localized_format!("The device runs only at {} samples.", min),
        BufferNote::OutsideRange { min, max, running: Some(n) } => {
            crate::localized_format!("The device allows {}–{} samples; it runs at its default buffer, {} samples.", min, max, n)
        }
        BufferNote::OutsideRange { min, max, running: None } => {
            crate::localized_format!("The device allows {}–{} samples; it runs at its default buffer.", min, max)
        }
        BufferNote::Refused { want, running: Some(n) } => {
            crate::localized_format!("The device did not take {} samples; it runs at its default buffer, {} samples.", want, n)
        }
        BufferNote::Refused { want, running: None } => {
            crate::localized_format!("The device did not take {} samples; it runs at its default buffer.", want)
        }
        BufferNote::Rounded { want, running } => crate::localized_format!("The device runs at {} samples, not {}.", running, want),
    }
}

/// Programmatic `setup.playback_engine` / `setup.hardware`. `device` is the output name and
/// `buffer_size` is any integer 16..=8192 or null (not rounded to the window's power-of-two list);
/// both go through [`audio_device_command`]. Delay compensation still goes through the engine
/// command, and only after the device change has been accepted. The result is the open device:
/// its name, the buffer actually in use (`buffer_size`, null for the device default), a
/// `buffer_note` when that is not the chosen size, its sample rate, and delay compensation.
/// `applied` is true only when an audio device is open.
pub fn setup_audio_command(app: &mut SoundApp, id: &str, p: &serde_json::Value) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    let mut audio = serde_json::Map::new();
    if let Some(device) = p.get("device") {
        if !device.is_null() && !device.is_string() {
            return Err("`device` must be a string or null".into());
        }
        audio.insert("output".to_string(), device.clone());
    }
    if let Some(buffer) = p.get("buffer_size") {
        audio.insert("buffer_size".to_string(), buffer.clone());
    }
    if !audio.is_empty() {
        audio_device_command(app, &Value::Object(audio))?;
    }
    if id == "setup.playback_engine"
        && let Some(on) = p.get("delay_compensation").and_then(Value::as_bool)
    {
        app.engine.execute("setup.playback_engine", &json!({"delay_compensation": on})).map_err(|e| e.to_string())?;
    }
    let applied = app.player.as_ref().is_some_and(|player| !player.silent);
    let (device, buffer_size, sample_rate) = match app.player.as_ref() {
        Some(player) => {
            let buffer = match player.device_buffer {
                Some(n) => json!(n),
                None => Value::Null,
            };
            (json!(player.device_name), buffer, json!(player.device_rate))
        }
        None => (Value::Null, Value::Null, json!(app.engine.session().sample_rate.hz())),
    };
    Ok(json!({
        "applied": applied,
        "device": device,
        "buffer_size": buffer_size,
        "buffer_note": buffer_note(app).map(|n| n.english()),
        "sample_rate": sample_rate,
        "bit_depth": app.engine.session().bit_depth,
        "delay_compensation": app.engine.session().edit.delay_compensation,
    }))
}

/// Setup › I/O: busses and output paths.
pub fn io_setup(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_io_setup;
    win(ctx, &mut open, "I/O Setup", vec2(620.0, 780.0), |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.label(egui::RichText::new(crate::localization::text("Busses")).strong());
            let busses = app.engine.session().busses.clone();
            egui::Grid::new("busses").num_columns(4).striped(true).show(ui, |ui| {
                for bus in busses.clone() {
                    let name = bus.name;
                    let key = egui::Id::unique(("bus_name", name.clone()));
                    let mut edit: String = ui.ctx().memory(|m| m.data.get_temp(key)).unwrap_or_else(|| name.clone());
                    let r = crate::widgets::named_text_field(
                        ui.text_edit_singleline(&mut edit),
                        &crate::localized_format!("Bus name: {name}", name = name),
                    );
                    ui.ctx().memory_mut(|m| m.data.insert_temp(key, edit.clone()));
                    if r.lost_focus() && edit != name {
                        let _ = app.run("setup.io", json!({"action": "rename_bus", "name": name, "new_name": edit}));
                    }
                    ui.vertical(|ui| {
                        ui.label(bus.format.label());
                        ambisonic_components(ui, &name, bus.format);
                    });
                    io_path_color::show(app, ui, soundcraft_model::route_color::Path::Bus(bus.id), &name, "set_bus_color");
                    if ui.small_button(crate::localization::text("Delete")).clicked() {
                        let _ = app.run("setup.io", json!({"action": "delete_bus", "name": name}));
                    }
                    ui.end_row();
                }
            });
            if ui.button(crate::localization::text("New Bus")).clicked() {
                let n = app.engine.session().busses.len() + 1;
                let _ = app.run("mix.new_bus", json!({"name": format!("Bus {n}")}));
            }
            ui.separator();
            // Defaults for paths created from this panel and from the New Track commands.
            let defaults = app.run("setup.io_defaults", json!({})).unwrap_or_else(|_| json!({}));
            let default_format = defaults["default_format_id"].as_str().unwrap_or("Stereo").to_string();
            let default_input_format = defaults["default_input_format_id"].as_str().unwrap_or("Stereo").to_string();
            let new_track_bus = defaults["new_track_bus"].as_str().unwrap_or("").to_string();
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Default New Path Width"));
                let combo =
                    egui::ComboBox::from_id_salt("io_default_format").selected_text(crate::localization::text(&default_format)).show_ui(ui, |ui| {
                        for format in soundcraft_model::ChannelFormat::ALL {
                            if ui.selectable_label(format.label() == default_format, crate::localization::text(format.label())).clicked()
                                && format.label() != default_format
                            {
                                let _ = app.run("setup.io_defaults", json!({"default_format": format.label()}));
                            }
                        }
                    });
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "Default New Path Width"));
                label.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, "Default New Path Width"));
            });
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Default New Input Width"));
                let combo = egui::ComboBox::from_id_salt("io_default_input_format")
                    .selected_text(crate::localization::text(&default_input_format))
                    .show_ui(ui, |ui| {
                        for format in soundcraft_model::ChannelFormat::ALL {
                            if ui.selectable_label(format.label() == default_input_format, crate::localization::text(format.label())).clicked()
                                && format.label() != default_input_format
                            {
                                let _ = app.run("setup.io_defaults", json!({"default_input_format": format.label()}));
                            }
                        }
                    });
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "Default New Input Width"));
                label.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, "Default New Input Width"));
            });
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("New Audio Tracks Route To"));
                let combo = egui::ComboBox::from_id_salt("io_new_track_bus")
                    .selected_text(if new_track_bus.is_empty() { "Main".to_string() } else { new_track_bus.clone() })
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(new_track_bus.is_empty(), crate::localization::text("Main")).clicked() {
                            let _ = app.run("setup.io_defaults", json!({"new_track_bus": null}));
                        }
                        for bus in &busses {
                            if ui.selectable_label(new_track_bus == bus.name, &bus.name).clicked() {
                                let _ = app.run("setup.io_defaults", json!({"new_track_bus": bus.name}));
                            }
                        }
                    });
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "New Audio Tracks Route To"));
                label.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, "New Audio Tracks Route To"));
            });
            ui.separator();
            ui.label(egui::RichText::new(crate::localization::text("Inputs")).strong());
            let mut preserve = app.ui.preserve_preamp_gains_on_open;
            if ui.checkbox(&mut preserve, crate::localization::text("Keep Preamp Gains When Opening Sessions")).changed() {
                let _ = app.run("ui.set", json!({"preserve_preamp_gains_on_open":preserve}));
            }
            let input_paths =
                app.run("setup.io_inputs", json!({"action": "list"})).ok().and_then(|report| report["paths"].as_array().cloned()).unwrap_or_default();
            for path in &input_paths {
                let name = path["name"].as_str().unwrap_or_default();
                let first = path["first_channel"].as_u64().unwrap_or(0) + 1;
                let channels = path["channels"].as_u64().unwrap_or(1);
                let detail = match path["parent"].as_str() {
                    Some(parent) => crate::localized_format!("{} — mono subpath of {} at channel {}", name, parent, first),
                    None => crate::localized_format!("{} — {} ch from channel {}", name, channels, first),
                };
                let bound = soundcraft_model::preamp::binding_for_input(&app.engine.session().edit, name);
                ui.horizontal(|ui| {
                    ui.label(detail);
                    match &bound {
                        Some(binding) => {
                            ui.label(crate::localized_format!("{} ch {}", binding.device, binding.channel));
                            if let Some(gain) = app.engine.preamp_hardware_gain(&binding.device, binding.channel) {
                                ui.label(crate::localized_format!("Current gain: {} dB", gain));
                            }

                            if ui.small_button(crate::localized_format!("Unbind preamp from {}", name)).clicked() {
                                let _ = app.run("setup.preamp_bindings", json!({"action":"remove","input":name}));
                            }
                        }
                        None => {
                            if ui.small_button(crate::localized_format!("Bind preamp to {}", name)).clicked() {
                                let used: Vec<u16> =
                                    soundcraft_model::preamp::bindings(&app.engine.session().edit).iter().map(|binding| binding.channel).collect();
                                if let Some(channel) = (1..=soundcraft_model::preamp::MOCK_CHANNELS).find(|channel| !used.contains(channel)) {
                                    let _ = app.run(
                                        "setup.preamp_bindings",
                                        json!({"action":"bind","input":name,"device":soundcraft_model::preamp::MOCK_DEVICE,"channel":channel}),
                                    );
                                }
                            }
                        }
                    }
                    if ui.small_button(crate::localized_format!("Delete input path {}", name)).clicked() {
                        let _ = app.run("setup.io_inputs", json!({"action": "delete", "name": name}));
                    }
                });
            }
            let input_key = ui.scope_id().with("io_new_input");
            let input_first_key = ui.scope_id().with("io_new_input_first");
            let mut input_name = ui.ctx().memory(|memory| memory.data.get_temp::<String>(input_key)).unwrap_or_default();
            let next_input = input_paths.iter().filter_map(|path| path["end_channel"].as_u64()).max().unwrap_or(0);
            let mut input_first =
                ui.ctx().memory(|memory| memory.data.get_temp::<String>(input_first_key)).unwrap_or_else(|| next_input.saturating_add(1).to_string());
            let first = input_first.trim().parse::<u64>().ok().filter(|channel| (1..=1024).contains(channel)).map(|channel| channel - 1);
            ui.horizontal(|ui| {
                let channel_name = crate::localization::text("First Input Channel");
                ui.label(channel_name);
                crate::widgets::named_text_field(
                    ui.add(egui::TextEdit::singleline(&mut input_first).desired_width(35.0).hint_text("1")),
                    channel_name,
                );
                let label = crate::localization::text("Input Path Name");
                crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(&mut input_name).hint_text(label).desired_width(130.0)), label);
                if ui
                    .add_enabled(!input_name.trim().is_empty() && first.is_some(), egui::Button::new(crate::localization::text("Add Input Path")))
                    .clicked()
                    && let Some(first) = first
                    && app.run("setup.io_inputs", json!({"action": "create", "name": input_name.trim(), "first_channel": first})).is_ok()
                {
                    let width = soundcraft_model::ChannelFormat::ALL
                        .iter()
                        .find(|format| format.label() == default_input_format)
                        .map_or(1, |format| format.channels());
                    input_name.clear();
                    input_first = first.saturating_add(width as u64).saturating_add(1).to_string();
                }
            });
            ui.ctx().memory_mut(|memory| {
                memory.data.insert_temp(input_key, input_name);
                memory.data.insert_temp(input_first_key, input_first);
            });
            ui.label(egui::RichText::new(crate::localization::text("Outputs")).strong());
            // Main output format: stereo, or a surround format (the mix and master faders follow).
            let main = app.engine.session().main_format();
            ui.horizontal(|ui| {
                let main_label = ui.label(crate::localization::text("Main output"));
                let format =
                    egui::ComboBox::from_id_salt("main_output_format").selected_text(crate::localization::text(main.label())).show_ui(ui, |ui| {
                        for f in soundcraft_model::ChannelFormat::ALL.into_iter().filter(|f| (2..=16).contains(&f.channels())) {
                            if ui.selectable_label(f == main, crate::localization::text(f.label())).clicked() && f != main {
                                let _ = app.run("setup.main_format", json!({"format": f.label()}));
                            }
                        }
                    });
                format.response.labelled_by(main_label.id);
                ui.label(egui::RichText::new(crate::localized_format!("{n} ch", n = main.channels())).small());
            });
            ambisonic_components(ui, crate::localization::text("Main output"), main);
            // Playback engines keep independent hardware assignments; recalling one leaves the
            // session's logical busses untouched. Keep this above the output list so its popup and
            // the restore action stay inside the window even when many paths are shown.
            let engine_key = ui.scope_id().with("io_engine");
            let mut engine = ui.ctx().memory(|memory| memory.data.get_temp::<String>(engine_key)).unwrap_or_else(|| "core_audio".into());
            ui.horizontal(|ui| {
                ui.label(crate::localization::text("Playback Engine I/O"));
                let combo = egui::ComboBox::from_id_salt("io_engine").selected_text(&engine).show_ui(ui, |ui| {
                    for candidate in ["core_audio", "asio", "alsa", "wasapi"] {
                        ui.selectable_value(&mut engine, candidate.to_string(), candidate);
                    }
                });
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "Playback Engine I/O"));
                if ui.button(crate::localization::text("Recall Engine I/O")).clicked() {
                    let _ = app.run("setup.io_engine_paths", json!({"engine": engine}));
                }
            });
            ui.ctx().memory_mut(|memory| memory.data.insert_temp(engine_key, engine));
            if ui.button(crate::localization::text("Restore Output Paths to Defaults")).clicked() {
                let _ = app.run("setup.io_paths_reset", json!({}));
            }
            // Live width-conversion notes: a track whose source layout differs from the output path's
            // layout is up- or downmixed on the way out. The engine recomputes this each frame, so a
            // note disappears as soon as the assignment matches again.
            let diagnostics = app.run("setup.io_output_diagnostics", json!({})).unwrap_or_else(|_| json!({}));
            let outputs = app.engine.session().outputs.clone();
            let fanouts = soundcraft_model::io_paths::output_fanouts(&app.engine.session().edit);
            for (index, output) in outputs.clone().into_iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = &output.name;
                    ui.vertical(|ui| {
                        ui.label(crate::localized_format!("{} — {} from channel {}", name, output.format.label(), output.first_channel + 1));
                        let mut active = soundcraft_model::io_paths::output_active(&app.engine.session().edit, name);
                        if ui.checkbox(&mut active, crate::localized_format!("Active output path {name}", name = name)).changed() {
                            let _ = app.run("setup.io_output_active", json!({"name": name, "active": active}));
                        }
                        let targets: Vec<_> = outputs
                            .iter()
                            .filter(|target| !target.name.eq_ignore_ascii_case(name) && target.format == output.format)
                            .cloned()
                            .collect();
                        if !targets.is_empty() {
                            ui.menu_button(crate::localization::text("Send To..."), |ui| {
                                for target in targets {
                                    let mut routed = fanouts
                                        .iter()
                                        .any(|fanout| fanout.source.eq_ignore_ascii_case(name) && fanout.target.eq_ignore_ascii_case(&target.name));
                                    if ui.checkbox(&mut routed, &target.name).changed() {
                                        let _ = app.run("setup.io_output_fanout", json!({"source": name, "target": target.name, "enabled": routed}));
                                    }
                                }
                            });
                        }
                        if output.format.is_ambisonic() && output.format.channels() > 4 {
                            ui.menu_button(crate::localization::text("Create"), |ui| {
                                for (order, label) in [(1, "1st Order Ambisonics"), (2, "2nd Order Ambisonics")] {
                                    let channels = (order + 1) * (order + 1);
                                    if channels >= output.format.channels() {
                                        continue;
                                    }
                                    let child = format!("{name} {}", crate::localization::text(label));
                                    if ui.button(crate::localization::text(label)).clicked() {
                                        let _ = app.run(
                                            "setup.io_output_subpath",
                                            json!({"parent": name, "name": child, "channels": channels, "offset": 0}),
                                        );
                                    }
                                }
                            });
                        }
                        for (from, to, tracks) in width_conversion_notes(&diagnostics, name) {
                            ui.label(
                                egui::RichText::new(crate::localized_format!("{} to {} for {} track(s)", from, to, tracks))
                                    .color(crate::theme::Tokens::current().meter_yellow)
                                    .small(),
                            );
                        }
                        let label = ui.label(crate::localized_format!("First hardware channel for {}", name));
                        let mut first = usize::from(output.first_channel) + 1;
                        let last = 1025usize.saturating_sub(output.format.channels()).max(1);
                        if ui.add(egui::DragValue::new(&mut first).range(1..=last)).labelled_by(label.id).changed() {
                            let _ = app.run("setup.io", json!({"action":"assign_output","name":name,"first_channel":first - 1}));
                        }
                        let natural: String = (1..=output.format.channels()).map(|channel| channel.to_string()).collect::<Vec<_>>().join(",");
                        let saved = soundcraft_model::io_paths::output_order(&app.engine.session().edit, name, output.format.channels());
                        let shown = saved.map_or_else(
                            || natural.clone(),
                            |order| order.iter().map(|channel| (channel + 1).to_string()).collect::<Vec<_>>().join(","),
                        );
                        let order_key = ui.scope_id().with(("io_output_order", name.clone()));
                        let mut order = ui.ctx().memory(|memory| memory.data.get_temp::<String>(order_key)).unwrap_or(shown);
                        let order_label = crate::localized_format!("Channel order for {}", name);
                        let field = ui.add(egui::TextEdit::singleline(&mut order).desired_width(90.0).hint_text("1,2,…"));
                        crate::widgets::named_text_field(field, &order_label);
                        if ui
                            .add_enabled(!order.trim().is_empty(), egui::Button::new(crate::localized_format!("Apply Channel Order for {}", name)))
                            .clicked()
                        {
                            let values: Vec<u16> = order
                                .split(',')
                                .filter_map(|value| value.trim().parse::<u16>().ok())
                                .map(|channel| channel.saturating_sub(1))
                                .collect();
                            let _ = app.run("setup.io_output_order", json!({"name": name, "order": values}));
                        }
                        ui.ctx().memory_mut(|memory| memory.data.insert_temp(order_key, order));
                        ambisonic_components(ui, name, output.format);
                    });
                    io_path_color::show(app, ui, soundcraft_model::route_color::Path::Output(name), name, "set_output_color");
                    if index > 0 && ui.small_button(crate::localization::text("Delete")).clicked() {
                        let _ = app.run("setup.io", json!({"action": "delete_output", "name": name}));
                    }
                });
            }
            let width = soundcraft_playback::required_output_channels(app.engine.session());
            let key = ui.scope_id().with("new_output");
            let format_edited_key = ui.scope_id().with("io_new_output_format_edited");
            let mut format_edited = ui.ctx().memory(|memory| memory.data.get_temp(format_edited_key).unwrap_or(false));
            let (mut name, mut first, mut format) = ui
                .ctx()
                .memory(|memory| memory.data.get_temp::<(String, u16, String)>(key))
                .unwrap_or_else(|| (String::new(), width.saturating_add(1).clamp(1, 1024), default_format.clone()));
            if !format_edited {
                format = default_format.clone();
            }
            ui.horizontal(|ui| {
                let name_label = crate::localization::text("Output Path Name");
                crate::widgets::named_text_field(
                    ui.add(egui::TextEdit::singleline(&mut name).hint_text(name_label).desired_width(130.0)),
                    name_label,
                );
                let before = format.clone();
                let combo = egui::ComboBox::from_id_salt("new_output_format").selected_text(crate::localization::text(&format)).show_ui(ui, |ui| {
                    for candidate in soundcraft_model::ChannelFormat::ALL {
                        ui.selectable_value(&mut format, candidate.label().to_string(), candidate.label());
                    }
                });
                format_edited |= format != before;
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "New Output Path Width"));
                let channel = ui.label(crate::localization::text("First Device Channel"));
                ui.add(egui::DragValue::new(&mut first).range(1..=1024)).labelled_by(channel.id);
            });
            let automatic_key = ui.scope_id().with("io_new_output_automatic");
            let bus_key = ui.scope_id().with("io_new_output_bus");
            let mut automatic = ui.ctx().memory(|memory| memory.data.get_temp(automatic_key).unwrap_or(false));
            let mut with_bus = ui.ctx().memory(|memory| memory.data.get_temp(bus_key).unwrap_or(false));
            ui.horizontal(|ui| {
                ui.checkbox(&mut automatic, crate::localization::text("Automatic Device Channels"));
                ui.checkbox(&mut with_bus, crate::localization::text("Create Matching Bus"));
                let label = if automatic {
                    "Add Output Automatically"
                } else if with_bus {
                    "Add Output with Matching Bus"
                } else {
                    "Add Stereo Output"
                };
                let action = if automatic {
                    "setup.io_output_automatic"
                } else if with_bus {
                    "setup.io_output_with_bus"
                } else {
                    "setup.io"
                };
                if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(crate::localization::text(label))).clicked() {
                    let result = if action == "setup.io" {
                        app.run(action, json!({"action": "create_output", "name": name.trim(), "first_channel": first - 1, "format": format}))
                    } else {
                        // Automatic and matching-bus creation choose the first free range themselves.
                        app.run(action, json!({"name": name.trim(), "format": format}))
                    };
                    if result.is_ok() {
                        name.clear();
                        first = 1;
                        format_edited = false;
                        ui.ctx().memory_mut(|memory| {
                            memory.data.remove::<(String, u16, String)>(key);
                            memory.data.remove::<bool>(automatic_key);
                            memory.data.remove::<bool>(bus_key);
                            memory.data.remove::<bool>(format_edited_key);
                        });
                    }
                }
            });
            ui.ctx().memory_mut(|memory| {
                memory.data.insert_temp(automatic_key, automatic);
                memory.data.insert_temp(bus_key, with_bus);
                memory.data.insert_temp(format_edited_key, format_edited);
                memory.data.insert_temp(key, (name, first, format));
            });
            // A second output path may deliberately share one physical pair; this is the supported
            // way to feed two hardware destinations from one logical output.
            ui.horizontal(|ui| {
                let source_key = ui.scope_id().with("io_share_source");
                let name_key = ui.scope_id().with("io_share_name");
                let mut source = ui.ctx().memory(|memory| memory.data.get_temp::<String>(source_key)).unwrap_or_default();
                let mut shared_name = ui.ctx().memory(|memory| memory.data.get_temp::<String>(name_key)).unwrap_or_default();
                let outputs: Vec<String> = app.engine.session().outputs.iter().map(|path| path.name.clone()).collect();
                if source.is_empty() {
                    source = outputs.first().cloned().unwrap_or_default();
                }
                let combo = egui::ComboBox::from_id_salt("io_share_source").selected_text(&source).show_ui(ui, |ui| {
                    for candidate in &outputs {
                        ui.selectable_value(&mut source, candidate.clone(), candidate);
                    }
                });
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "Share Source Output"));
                crate::widgets::named_text_field(
                    ui.add(egui::TextEdit::singleline(&mut shared_name).hint_text("New shared path").desired_width(120.0)),
                    "New shared path",
                );
                if ui
                    .add_enabled(
                        !source.is_empty() && !shared_name.trim().is_empty(),
                        egui::Button::new(crate::localization::text("Share Physical Channels")),
                    )
                    .clicked()
                {
                    let _ = app.run("setup.io_output_share", json!({"name": source, "new_name": shared_name.trim()}));
                    shared_name.clear();
                }
                ui.ctx().memory_mut(|memory| {
                    memory.data.insert_temp(source_key, source);
                    memory.data.insert_temp(name_key, shared_name);
                });
            });
            if app.player.as_ref().is_some_and(|player| width > player.output_route_channels())
                && ui.button(crate::localization::text("Reconnect audio device")).clicked()
            {
                app.reconnect_audio();
            }
            // The monitor path can follow a local pair without disturbing delivery paths.
            let outputs: Vec<String> = app.engine.session().outputs.iter().map(|path| path.name.clone()).collect();
            let monitor_key = ui.scope_id().with("io_monitor_output");
            let mut monitor = ui.ctx().memory(|memory| memory.data.get_temp::<String>(monitor_key)).unwrap_or_default();
            if monitor.is_empty() {
                monitor = outputs.first().cloned().unwrap_or_default();
            }
            ui.horizontal(|ui| {
                ui.label(crate::localization::text("Monitor Through"));
                let combo = egui::ComboBox::from_id_salt("io_monitor_output").selected_text(&monitor).show_ui(ui, |ui| {
                    for candidate in &outputs {
                        ui.selectable_value(&mut monitor, candidate.clone(), candidate);
                    }
                });
                combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::ComboBox, true, "Monitor Through"));
                if ui.add_enabled(!monitor.is_empty(), egui::Button::new(crate::localization::text("Remap Monitor Path"))).clicked()
                    && let Ok(report) = app.run("setup.io_monitor_remap", json!({"output": monitor}))
                {
                    if let (Some(from), Some(to)) = (report["conversion"]["from"].as_str(), report["conversion"]["to"].as_str()) {
                        app.ui.status = crate::localized_format!("Monitor conversion: {} to {}", from, to);
                    } else {
                        app.ui.status = crate::localized_format!("Monitoring through {}", report["monitor"].as_str().unwrap_or(&monitor));
                    }
                }
                if ui.button(crate::localization::text("Restore Monitor Path")).clicked() {
                    let _ = app.run("setup.io_monitor_remap", json!({"restore": true}));
                }
            });
            ui.ctx().memory_mut(|memory| memory.data.insert_temp(monitor_key, monitor));
            // Auditions can leave the main output for their own mono or stereo path.
            let current_audition = {
                let session = app.engine.session();
                soundcraft_model::io_paths::audition_output_name(&session.edit)
                    .and_then(|name| session.outputs.iter().find(|output| output.name.eq_ignore_ascii_case(name)))
                    .map_or_else(String::new, |output| output.name.clone())
            };
            let audition_key = ui.scope_id().with("io_audition_output");
            let mut audition = ui.ctx().memory(|memory| memory.data.get_temp::<String>(audition_key)).unwrap_or_else(|| current_audition.clone());
            if audition != current_audition {
                audition = current_audition.clone();
            }
            let previous_audition = audition.clone();
            let audition_paths: Vec<String> =
                app.engine.session().outputs.iter().filter(|path| (1..=2).contains(&path.format.channels())).map(|path| path.name.clone()).collect();
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::localization::text("Audition Through"));
                let main = ui
                    .add(egui::Button::new(crate::localization::text("Main Output")).selected(audition.is_empty()))
                    .on_hover_text(crate::localization::text("Play auditions on the main output"));
                main.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, audition.is_empty(), "Audition Main Output"));
                if main.clicked() {
                    audition.clear();
                }
                for candidate in &audition_paths {
                    let response = ui.add(egui::Button::new(candidate).selected(&audition == candidate));
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, &audition == candidate, format!("Audition {candidate}"))
                    });
                    if response.clicked() {
                        audition.clone_from(candidate);
                    }
                }
                if audition != previous_audition {
                    let output = (!audition.is_empty()).then(|| audition.clone());
                    let _ = app.run("setup.io_audition_output", json!({"output": output}));
                }
            });
            ui.ctx().memory_mut(|memory| memory.data.insert_temp(audition_key, audition));
            io_routing_problems(app, ui);
            session_output_map_controls(app, ui);
        });
    });
    app.ui.show_io_setup = open;
}

/// The route review the open flow points at: every physical destination that is missing, every
/// accidental path overlap and every fed bus no input consumes, with a direct repair action.
fn io_routing_problems(app: &mut SoundApp, ui: &mut egui::Ui) {
    let report = app.run("setup.io_output_diagnostics", json!({})).unwrap_or_else(|_| json!({}));
    ui.separator();
    ui.label(egui::RichText::new(crate::localization::text("Routing Problems")).strong());
    if report["complete"].as_bool().unwrap_or(true) {
        ui.label(crate::localization::text("All track, send and bus routes reach a live destination."));
        return;
    }
    for missing in report["missing_outputs"].as_array().cloned().unwrap_or_default() {
        let Some(track) = missing["track"].as_u64() else { continue };
        let track_name = missing["track_name"].as_str().unwrap_or("Track");
        let output = missing["name"].as_str().unwrap_or("output");
        ui.horizontal(|ui| {
            ui.label(crate::localized_format!("{} routes to missing output {}", track_name, output));
            if ui.small_button(crate::localized_format!("Select {}", track_name)).clicked() {
                let _ = app.run("edit.select", json!({"tracks": [track]}));
            }
            if ui.small_button(crate::localized_format!("Repair {} to Main", track_name)).clicked() {
                let _ = app.run("track.output", json!({"tracks": [track], "output": "main"}));
            }
        });
    }
    for overlap in report["partial_overlaps"].as_array().cloned().unwrap_or_default() {
        let first = overlap["first"].as_str().unwrap_or("path");
        let second = overlap["second"].as_str().unwrap_or("path");
        ui.label(crate::localized_format!("{} and {} share only part of their hardware channels", first, second));
    }
    for path in report["out_of_range"].as_array().cloned().unwrap_or_default() {
        let name = path["name"].as_str().unwrap_or("path");
        let end = path["end_channel"].as_u64().unwrap_or(0);
        let available = path["available_channels"].as_u64().unwrap_or(0);
        ui.label(crate::localized_format!("{} ends at channel {} but the device has {} channels", name, end, available));
    }
    for bus in report["unmapped_busses"].as_array().cloned().unwrap_or_default() {
        let name = bus["name"].as_str().unwrap_or("bus");
        let fed_by = bus["fed_by"].as_u64().unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label(crate::localized_format!("Bus {} is fed by {} track(s) but no input returns it", name, fed_by));
            if ui.small_button(crate::localized_format!("Show tracks using {}", name)).clicked()
                && let Some(id) = bus["bus"].as_u64()
            {
                let _ = app.run("view.bus_users", json!({"bus": id}));
            }
        });
    }
}

/// The width conversions of the tracks assigned to one output path, grouped by layout pair.
fn width_conversion_notes(diagnostics: &serde_json::Value, output: &str) -> Vec<(String, String, usize)> {
    let Some(list) = diagnostics["width_conversions"].as_array() else { return Vec::new() };
    let mut counts: std::collections::BTreeMap<(String, String), usize> = std::collections::BTreeMap::new();
    for conversion in list {
        if conversion["output"].as_str() != Some(output) {
            continue;
        }
        let (Some(from), Some(to)) = (conversion["from"].as_str(), conversion["to"].as_str()) else { continue };
        *counts.entry((from.to_string(), to.to_string())).or_default() += 1;
    }
    counts.into_iter().map(|((from, to), tracks)| (from, to, tracks)).collect()
}

fn ambisonic_components(ui: &mut egui::Ui, path: &str, format: soundcraft_model::ChannelFormat) {
    if format.is_ambisonic() {
        let label = crate::localized_format!("Ambisonic components for {path}", path = path);
        ui.menu_button(label, |ui| {
            ui.label("ACN / SN3D");
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for component in soundcraft_model::ambisonic_component_labels(format) {
                    ui.label(component);
                }
            });
        });
    }
}

fn session_output_map_controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_engine::OutputAssignmentIssue;
    let text = crate::localization::text;
    ui.separator();
    if ui.button(text("Capture Session Output Map")).clicked() {
        match app.run("setup.capture_session_output_map", json!({})) {
            Ok(report) => app.ui.status = crate::localized_format!("Captured {} output path(s)", report["paths"].as_u64().unwrap_or_default()),
            Err(error) => app.ui.status = error,
        }
    }
    let channels = app.session_output_channels();
    let Some(assignments) = soundcraft_engine::session_output_map(app.engine.session(), channels) else { return };
    if ui.button(text("Restore Session Output Map")).clicked() {
        match app.run("setup.restore_session_output_map", json!({})) {
            Ok(report) => {
                let restored = report["restored"].as_u64().unwrap_or_default();
                let skipped = report["skipped"].as_u64().unwrap_or_default();
                app.ui.status = crate::localized_format!("Restored {} output path(s) · {} unavailable", restored, skipped);
            }
            Err(error) => app.ui.status = error,
        }
    }
    egui::Grid::new("session_output_map").striped(true).show(ui, |ui| {
        for assignment in assignments {
            let issue = match assignment.issue {
                Some(OutputAssignmentIssue::MissingPath) => "Output path is missing",
                Some(OutputAssignmentIssue::DifferentFormat) => "Output path format has changed",
                Some(OutputAssignmentIssue::UnavailableChannels) => "Saved hardware channels are unavailable",
                None => "",
            };
            ui.label(assignment.name);
            ui.label(crate::localized_format!("Saved channel {}", assignment.saved_first_channel + 1));
            if let Some(current) = assignment.current_first_channel {
                ui.label(crate::localized_format!("Current channel {}", current + 1));
            } else {
                ui.label("—");
            }
            ui.label(text(issue));
            ui.end_row();
        }
    });
}

/// Setup › Keyboard Shortcuts.
pub fn shortcuts_window(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_shortcuts;
    let mac = ctx.os().is_mac();
    win(ctx, &mut open, "Keyboard Shortcuts", vec2(520.0, 480.0), |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("sc").num_columns(3).striped(true).show(ui, |ui| {
                let engine = soundcraft_engine::command_specs().iter().map(|c| (c.shortcut, c.label, c.menu.join(" › ")));
                let windows = crate::menus::UI_COMMANDS.iter().map(|c| (c.3, c.1, c.2.replace(" > ", " › ")));
                for (shortcut, label, menu) in engine.chain(windows) {
                    let Some(shortcut) = shortcut else { continue };
                    ui.label(egui::RichText::new(crate::shortcuts::display_shortcut(shortcut, mac)).font(mono(11.0)));
                    ui.label(crate::localization::text(label));
                    let menu = menu.split(" › ").map(crate::localization::text).collect::<Vec<_>>().join(" › ");
                    ui.label(egui::RichText::new(menu).small());
                    ui.end_row();
                }
            });
        });
    });
    app.ui.show_shortcuts = open;
}

/// Clip Effects: per-clip EQ, dynamics and gain (stored as `clip_fx.<clip>.*` values).
pub fn clip_effects(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_clip_effects;
    win(ctx, &mut open, "Clip Effects", vec2(560.0, 420.0), |ui| {
        let s = app.engine.session();
        let clip = s.edit.selected_clips.iter().copied().find(|&id| s.find_clip(id).is_some_and(|(_, c)| c.is_audio())).or_else(|| {
            s.tracks
                .iter()
                .filter(|t| s.edit.selected_tracks.contains(&t.id))
                .flat_map(|t| t.clips().iter())
                .find(|c| c.range().contains(s.edit.selection.start) && c.is_audio())
                .map(|c| c.id)
        });
        let Some(cid) = clip else {
            ui.label(crate::localization::text("Select an audio clip."));
            return;
        };
        let name = app.engine.session().find_clip(cid).map(|(_, c)| c.name.clone()).unwrap_or_default();
        let bypass = app.engine.session().edit.flag(&format!("clip_fx.bypass.{}", cid.0));
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&name).strong());
            if ui.selectable_label(bypass, crate::localization::text("Bypass")).clicked() {
                let _ = app.run("clip.effects_bypass", json!({"clips": [cid.0]}));
            }
            if ui.button(crate::localization::text("Render")).clicked() {
                let _ = app.run("clip.effects_render", json!({"clips": [cid.0]}));
            }
            ui.menu_button(crate::localization::text("Presets"), |ui| {
                for (label, command) in [("Save Preset…", "clip.save_effects_preset"), ("Recall Preset…", "clip.recall_effects_preset")] {
                    if ui.button(crate::localization::text(label)).clicked() {
                        let _ = app.dialogs.open_for_command(&app.engine, command);
                        ui.close();
                    }
                }
            });
            if ui.button(crate::localization::text("Clear")).clicked() {
                let _ = app.run("edit.clear_clip_effects", json!({"clips": [cid.0]}));
            }
        });
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut inverted = soundcraft_mix::clip_effects_status(app.engine.session(), cid).input_inverted;
            if ui.checkbox(&mut inverted, crate::localization::text("Invert Input Polarity")).changed() {
                let _ = app.run("clip.effects_polarity", json!({"clips": [cid.0], "value": inverted}));
            }
            clip_fx_gain_slider(app, ui, cid, soundcraft_mix::CLIP_FX_INPUT_TRIM, "Clip effects input trim (dB)", f64::from(soundcraft_dsp::MIN_DB));
            ui.horizontal_wrapped(|ui| {
                clip_input_cut(app, ui, cid, soundcraft_mix::ClipInputCut::Low);
                clip_input_cut(app, ui, cid, soundcraft_mix::ClipInputCut::High);
            });
            clip_effect_order_picker(app, ui, cid);
            let status = soundcraft_mix::clip_effects_status(app.engine.session(), cid);
            clip_eq::show(&mut app.engine, ui, cid, status.bypassed || status.eq_bypassed);
            ui.columns(2, |cols| {
                let [eq, dynamics] = cols else { return };
                eq.label(egui::RichText::new(crate::localization::text("EQ")).strong());
                clip_eq_bypass(app, eq, cid);
                clip_effect_module(app, eq, cid, "eq_7band", "eq.");
                let mode = clip_dynamics_selector(app, dynamics, cid);
                clip_effect_module(app, dynamics, cid, mode.plugin(), mode.prefix());
            });
            clip_fx_gain_slider(app, ui, cid, "gain", "Clip effects gain (dB)", -36.0);
        });
    });
    app.ui.show_clip_effects = open;
}

fn clip_effect_order_picker(app: &mut SoundApp, ui: &mut Ui, clip: ClipId) {
    use soundcraft_mix::{ClipEffectOrder, ClipEffectStage};

    let before = ClipEffectOrder::of(app.engine.session(), clip);
    let mut order = before;
    let label = |order: ClipEffectOrder| order.stages().map(|stage| crate::localization::text(stage.label())).join(" > ");
    let caption = crate::localization::text("Effect order");
    egui::ComboBox::new(("clip_effect_order", clip.0), caption)
        .selected_text(label(order))
        .show_ui(ui, |ui| {
            for candidate in ClipEffectOrder::ALL {
                ui.selectable_value(&mut order, candidate, label(candidate));
            }
        })
        .response
        .accessible_name(caption);
    if order != before {
        let _ = app.run("clip.effects_order", json!({"clips": [clip], "order": order.stages().map(ClipEffectStage::id)}));
    }
}

fn clip_input_cut(app: &mut SoundApp, ui: &mut Ui, clip: ClipId, cut: soundcraft_mix::ClipInputCut) {
    use soundcraft_mix::{CLIP_CUT_MAX_HZ, CLIP_CUT_MIN_HZ, ClipInputCut};
    let (mut enabled, frequency) = cut.settings(app.engine.session(), clip);
    let (toggle, label) = match cut {
        ClipInputCut::Low => ("Low Cut", "Low Cut Frequency (Hz)"),
        ClipInputCut::High => ("High Cut", "High Cut Frequency (Hz)"),
    };
    ui.group(|ui| {
        if ui.checkbox(&mut enabled, crate::localization::text(toggle)).changed() {
            set_clip_fx_number(app, clip, cut.enabled_key(), f64::from(u8::from(enabled)), None);
        }
        let mut hz = f64::from(frequency);
        let response = crate::widgets::FineSlider::new(&mut hz, f64::from(CLIP_CUT_MIN_HZ)..=f64::from(CLIP_CUT_MAX_HZ))
            .text(crate::localization::text(label))
            .logarithmic(true)
            .default_value(f64::from(cut.default_hz()))
            .show(ui);
        if response.changed() {
            set_clip_fx_number(app, clip, cut.frequency_key(), hz, Some(ui));
        }
        if response.drag_stopped() || response.lost_focus() {
            app.engine.end_merge();
        }
    });
}

fn clip_eq_bypass(app: &mut SoundApp, ui: &mut Ui, clip: ClipId) {
    let mut bypass = soundcraft_mix::clip_effects_status(app.engine.session(), clip).eq_bypassed;
    if ui.checkbox(&mut bypass, crate::localization::text("Bypass EQ")).changed() {
        set_clip_fx_number(app, clip, soundcraft_mix::CLIP_EQ_BYPASS, f64::from(u8::from(bypass)), None);
    }
}

fn set_clip_fx_number(app: &mut SoundApp, clip: ClipId, key: &str, value: f64, merge_ui: Option<&Ui>) {
    let mut params = serde_json::Map::new();
    params.insert(key.to_owned(), json!(value));
    let command = json!({"clips": [clip.0], "params": params});
    if let Some(ui) = merge_ui {
        let gesture = format!("cfx:{}:{key}", clip.0);
        // Alt-click after text entry starts a separate undo step. A held automation pass
        // continues using its own undo key.
        if ui.input(|i| i.modifiers.alt && i.pointer.any_released()) && app.engine.merge_key() == Some(gesture.as_str()) {
            app.engine.end_merge();
        }
        let _ = app.engine.execute_merged("clip.effects_set", &command, &gesture);
    } else {
        let _ = app.run("clip.effects_set", command);
    }
}

fn clip_fx_gain_slider(app: &mut SoundApp, ui: &mut Ui, clip: soundcraft_model::ClipId, key: &str, label: &str, min_db: f64) {
    let stored = format!("clip_fx.{}.{key}", clip.0);
    let before = app.engine.session().edit.values.get(&stored).copied().unwrap_or_default();
    let mut value = before;
    crate::widgets::FineSlider::new(&mut value, min_db..=f64::from(soundcraft_mix::CLIP_FX_MAX_GAIN_DB))
        .text(crate::localization::text(label))
        .default_value(0.0)
        .show(ui);
    if (value - before).abs() > f64::EPSILON {
        set_clip_fx_number(app, clip, key, value, Some(ui));
    }
}

fn clip_dynamics_selector(app: &mut SoundApp, ui: &mut Ui, clip: soundcraft_model::ClipId) -> soundcraft_mix::ClipDynamics {
    use soundcraft_mix::ClipDynamics;
    let before = ClipDynamics::of(app.engine.session(), clip);
    let mut mode = before;
    let label = |mode| {
        crate::localization::text(match mode {
            ClipDynamics::Compressor => "Compressor",
            ClipDynamics::Gate => "Expander/Gate",
        })
    };
    let caption = crate::localization::text("Dynamics Processor");
    egui::ComboBox::new(("clip_dynamics", clip.0), caption)
        .selected_text(label(mode))
        .show_ui(ui, |ui| {
            for option in [ClipDynamics::Compressor, ClipDynamics::Gate] {
                ui.selectable_value(&mut mode, option, label(option));
            }
        })
        .response
        .accessible_name(caption);
    if mode != before {
        let _ = app.run("clip.effects_set", json!({"clips": [clip.0], "dynamics": mode.id()}));
    }
    ClipDynamics::of(app.engine.session(), clip)
}

fn clip_effect_module(app: &mut SoundApp, ui: &mut Ui, clip: soundcraft_model::ClipId, plugin: &str, prefix: &str) {
    let Some(info) = soundcraft_dsp::plugin_info(plugin) else { return };
    for p in info.params {
        let key = format!("{prefix}{}", p.id);
        let stored = format!("clip_fx.{}.{key}", clip.0);
        let before = app.engine.session().edit.values.get(&stored).copied().unwrap_or_else(|| f64::from(p.default));
        let mut value = before;
        crate::widgets::FineSlider::new(&mut value, f64::from(p.min)..=f64::from(p.max))
            .text(crate::localization::text(p.name))
            .logarithmic(p.taper == soundcraft_dsp::Taper::Log && p.min > 0.0)
            .default_value(f64::from(p.default))
            .show(ui);
        if (value - before).abs() > f64::EPSILON {
            set_clip_fx_number(app, clip, &key, value, Some(ui));
        }
    }
}

#[cfg(test)]
mod clip_dynamics_tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_mix::ClipDynamics;
    use soundcraft_model::{ChannelFormat, Clip, SourceId, TrackKind};

    #[test]
    fn clip_effects_input_cut_controls_remain_on_when_eq_is_bypassed() {
        use egui::accesskit::Toggled;
        use soundcraft_mix::{ClipInputCut, clip_effects_status};

        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let session = app.engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let clip = session.new_clip_id();
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, "Test clip", SourceId(9), 0, 0, 100));
        app.run("clip.effects_set", json!({"clip": clip, "params": {"eq.mid_gain": 6.0, "filter.low_cut_hz": 400.0, "filter.high_cut_hz": 6000.0}}))
            .unwrap();
        let mut harness = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(900.0, 600.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                clip_input_cut(app, ui, clip, ClipInputCut::Low);
                clip_input_cut(app, ui, clip, ClipInputCut::High);
                clip_eq_bypass(app, ui, clip);
            },
            app,
        );
        harness.run_steps(3);
        for label in ["Low Cut", "High Cut", "Bypass EQ"] {
            harness.get_by_label(label).click();
            harness.run_steps(2);
        }
        for label in ["Low Cut", "High Cut", "Bypass EQ"] {
            assert_eq!(harness.get_by_label(label).accesskit_node().toggled(), Some(Toggled::True));
        }
        let session = harness.state().engine.session();
        assert_eq!(ClipInputCut::Low.settings(session, clip), (true, 400.0));
        assert_eq!(ClipInputCut::High.settings(session, clip), (true, 6000.0));
        assert!(clip_effects_status(session, clip).eq_bypassed);
    }

    #[test]
    fn clip_effects_polarity_checkbox_follows_the_selected_clip() {
        use egui::accesskit::Toggled;
        use soundcraft_mix::clip_effects_status;

        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let session = app.engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let target = session.new_clip_id();
        let other = session.new_clip_id();
        session
            .track_mut(track)
            .unwrap()
            .playlist_mut()
            .unwrap()
            .clips
            .extend([Clip::audio(target, "Selected", SourceId(9), 0, 0, 100), Clip::audio(other, "Other", SourceId(9), 0, 100, 100)]);
        session.edit.selected_clips = vec![target];
        app.ui.show_clip_effects = true;
        let mut harness = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app: &mut SoundApp| clip_effects(app, ui.ctx()), app);
        harness.run_steps(3);
        let label = "Invert Input Polarity";
        assert_eq!(harness.get_by_label(label).accesskit_node().toggled(), Some(Toggled::False));
        harness.get_by_label(label).click();
        harness.run_steps(2);
        assert_eq!(harness.get_by_label(label).accesskit_node().toggled(), Some(Toggled::True));
        harness.state_mut().engine.session_mut().edit.selected_clips = vec![other];
        harness.run_steps(2);
        assert_eq!(harness.get_by_label(label).accesskit_node().toggled(), Some(Toggled::False));
        assert!(clip_effects_status(harness.state().engine.session(), target).input_inverted);
        assert!(!clip_effects_status(harness.state().engine.session(), other).input_inverted);
    }

    #[test]
    fn clip_effects_shows_independent_input_trim_and_output_gain_values() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let session = app.engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let clip = session.new_clip_id();
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, "Selected", SourceId(9), 0, 0, 100));
        session.edit.selected_clips = vec![clip];
        app.run("clip.effects_set", json!({"clip": clip, "params": {"input_trim": -80.0, "gain": -6.0}})).unwrap();

        let mut harness = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(800.0, 360.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                clip_fx_gain_slider(
                    app,
                    ui,
                    clip,
                    soundcraft_mix::CLIP_FX_INPUT_TRIM,
                    "Clip effects input trim (dB)",
                    f64::from(soundcraft_dsp::MIN_DB),
                );
                clip_fx_gain_slider(app, ui, clip, "gain", "Clip effects gain (dB)", -36.0);
            },
            app,
        );
        harness.run_steps(2);
        for (label, value) in [("Clip effects input trim (dB)", -80.0), ("Clip effects gain (dB)", -6.0)] {
            let node = harness.query_all_by_label(label).find(|node| node.accesskit_node().role() == egui::Role::Slider).unwrap();
            assert_eq!(node.accesskit_node().numeric_value(), Some(value));
        }
        let edit = &harness.state().engine.session().edit;
        assert_eq!(edit.values.get(&format!("clip_fx.{}.input_trim", clip.0)), Some(&-80.0));
        assert_eq!(edit.values.get(&format!("clip_fx.{}.gain", clip.0)), Some(&-6.0));
    }

    #[test]
    fn clip_dynamics_selector_applies_gate_to_the_selected_clip_only() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let session = app.engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let selected = session.new_clip_id();
        let other = session.new_clip_id();
        let lane = session.track_mut(track).unwrap().playlist_mut().unwrap();
        lane.clips.extend([Clip::audio(selected, "Selected", SourceId(9), 0, 0, 100), Clip::audio(other, "Other", SourceId(9), 0, 100, 100)]);

        let mut harness = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(640.0, 360.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                let mode = clip_dynamics_selector(app, ui, selected);
                clip_effect_module(app, ui, selected, mode.plugin(), mode.prefix());
            },
            app,
        );
        harness.run_steps(2);
        harness.query_all_by_label("Dynamics Processor").find(|node| node.accesskit_node().role() == egui::Role::ComboBox).unwrap().click();
        harness.run_steps(2);
        harness.get_by_label("Expander/Gate").click();
        harness.run_steps(2);
        let session = harness.state().engine.session();
        assert_eq!(ClipDynamics::of(session, selected), ClipDynamics::Gate);
        assert_eq!(ClipDynamics::of(session, other), ClipDynamics::Compressor);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod audio_health_tests {
    use super::*;

    #[test]
    fn window_command_renders_report_and_close_clears_snapshot() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("window.audio_health", json!({"value": true})).unwrap();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| audio_health(&mut app, ui.ctx()));
        output.textures_delta.clear();
        assert_eq!(app.audio_health_report.as_ref().unwrap().as_ref().unwrap()["healthy"], true);
        assert!(!app.engine.is_dirty());
        app.run("window.hide_floating", json!({})).unwrap();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| audio_health(&mut app, ui.ctx()));
        output.textures_delta.clear();
        assert!(!app.ui.show_audio_health);
        assert!(app.audio_health_report.is_none());
        app.run("window.audio_health", json!({"value": true})).unwrap();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| audio_health(&mut app, ui.ctx()));
        output.textures_delta.clear();
        assert!(app.audio_health_report.is_some());
    }
}

#[cfg(test)]
mod io_setup_tests {
    use super::io_setup;
    use crate::SoundApp;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, OutputPath, Route, Session, TrackId, TrackKind};

    fn harness(session: Session) -> Harness<'static, SoundApp> {
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.ui.show_io_setup = true;
        Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_300.0, 900.0))
            .build_ui_state(|ui, app: &mut SoundApp| io_setup(app, ui.ctx()), app)
    }

    fn session_with(outputs: &[(&str, u16, ChannelFormat)]) -> Session {
        let mut session = Session::default();
        session.outputs =
            outputs.iter().map(|(name, first, format)| OutputPath { name: (*name).into(), first_channel: *first, format: *format }).collect();
        session
    }

    #[test]
    fn monitor_remap_moves_only_the_master_and_restores_it() {
        let mut session = session_with(&[("Studio 5.1", 0, ChannelFormat::Surround51), ("Laptop", 6, ChannelFormat::Stereo)]);
        let master = session.add_track(TrackKind::Master, ChannelFormat::Surround51, Some("Monitor Master"));
        let delivery = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Delivery"));
        session.track_mut(master).unwrap().mixer.output = Route::Hardware("Studio 5.1".into());
        session.track_mut(delivery).unwrap().mixer.output = Route::Hardware("Studio 5.1".into());
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Monitor Through").click();
        h.run_steps(2);
        h.get_by_label("Laptop").click();
        h.run_steps(2);
        h.get_by_label("Remap Monitor Path").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert_eq!(session.track(master).unwrap().mixer.output, Route::Hardware("Laptop".into()));
        assert_eq!(session.track(delivery).unwrap().mixer.output, Route::Hardware("Studio 5.1".into()), "delivery routing is preserved");
        assert_eq!(h.state().ui.status, "Monitor conversion: 5.1 to Stereo", "the panel states the layout conversion");
        h.get_by_label("Restore Monitor Path").click();
        h.run_steps(2);
        assert_eq!(h.state().engine.session().track(master).unwrap().mixer.output, Route::Hardware("Studio 5.1".into()));
    }

    #[test]
    fn keep_preamp_on_open_adopts_the_live_channel_gain_without_touching_the_saved_project() {
        const DEVICE: &str = soundcraft_model::preamp::MOCK_DEVICE;
        let project = |input: &str, gain: f32, digital: f32| {
            let mut e = soundcraft_engine::Engine::default();
            e.execute("setup.io_inputs", &json!({"action":"create","name":input,"format":"mono","first_channel":0})).unwrap();
            e.execute("setup.preamp_bindings", &json!({"action":"bind","input":input,"channel":1,"gain_db":gain})).unwrap();
            let track = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
            let track = e.session_mut().track_mut(track).unwrap();
            track.mixer.input = Route::Hardware(input.into());
            track.mixer.trim_db = digital;
            e
        };
        let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Keep-Preamp").unwrap();
        let path = folder.join("Other.scraft");
        let mut other = project("Booth A", 35.0, -4.0);
        other.execute("setup.io_inputs", &json!({"action":"create","name":"Booth B","format":"mono","first_channel":1})).unwrap();
        other.execute("setup.preamp_bindings", &json!({"action":"bind","input":"Booth B","channel":2,"gain_db":18.0})).unwrap();
        soundcraft_engine::io::save_session(&mut other, path.to_str().unwrap()).unwrap();
        let original = std::fs::read(&path).unwrap();

        let mut h = harness(project("Studio A", 12.0, 1.0).session().clone());
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::CheckBox, "Keep Preamp Gains When Opening Sessions").click_accesskit();
        h.run_steps(3);
        assert!(h.state().ui.preserve_preamp_gains_on_open);
        assert!(h.state_mut().take_recent_changed(), "the preference is scheduled for persistence");
        h.state_mut().run("session.open", json!({"path":path})).unwrap();
        h.run_steps(3);
        h.get_by_label("Current gain: 12 dB");
        let app = h.state_mut();
        assert_eq!(app.engine.preamp_hardware_gain(DEVICE, 1), Some(12.0), "adoption follows the device channel, not the project's input name");
        assert_eq!(app.engine.preamp_hardware_gain(DEVICE, 2), Some(18.0), "a new channel has no previously established live gain");
        let track = app.engine.session().track_by_name("Dialogue").unwrap();
        assert_eq!(track.mixer.trim_db, -4.0);
        assert_eq!(track.mixer.input, Route::Hardware("Booth A".into()));
        let track = track.id;
        let gain = app.run("mix.preamp_gain", json!({"track":track.0})).unwrap();
        assert_eq!(gain["hardware_gain_db"], 12.0);
        assert_eq!(gain["gain_db"], 12.0, "the working session and readback agree");
        assert_eq!(std::fs::read(&path).unwrap(), original, "opening leaves the saved project unchanged");

        app.run("ui.set", json!({"preserve_preamp_gains_on_open":false})).unwrap();
        app.run("session.open", json!({"path":path})).unwrap();
        assert_eq!(app.engine.preamp_hardware_gain(DEVICE, 1), Some(35.0), "disabling the preference restores normal recall");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_input_rows_bind_and_release_a_mock_preamp() {
        let mut session = Session::default();
        soundcraft_model::io_paths::set_input_path(&mut session.edit, "Mic A", 0, 1, None);
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_label("Bind preamp to Mic A").click();
        h.run_steps(2);
        let binding = soundcraft_model::preamp::binding_for_input(&h.state().engine.session().edit, "Mic A").unwrap();
        assert_eq!((binding.device.as_str(), binding.channel), (soundcraft_model::preamp::MOCK_DEVICE, 1));
        h.get_by_label("Unbind preamp from Mic A").click();
        h.run_steps(2);
        assert!(soundcraft_model::preamp::binding_for_input(&h.state().engine.session().edit, "Mic A").is_none());
    }

    #[test]
    fn the_audition_selector_keeps_previews_off_the_main_output() {
        let session =
            session_with(&[("Studio 5.1", 0, ChannelFormat::Surround51), ("Laptop", 6, ChannelFormat::Stereo), ("Cue", 8, ChannelFormat::Mono)]);
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::Button, "Audition Cue").click_accesskit();
        h.run_steps(2);
        assert_eq!(
            h.state_mut().engine.execute("setup.io_audition_output", &json!({})).unwrap(),
            json!({"output":"Cue","first_channel":8,"channels":1}),
            "the widget applies the dedicated audition path"
        );
        h.get_by_role_and_label(egui::Role::Button, "Audition Main Output").click_accesskit();
        h.run_steps(2);
        assert_eq!(h.state_mut().engine.execute("setup.io_audition_output", &json!({})).unwrap()["output"], serde_json::Value::Null);
    }

    #[test]
    fn input_and_output_defaults_create_paths_from_the_panel() {
        let mut h = harness(Session::default());
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Default New Input Width").click();
        h.run_steps(2);
        h.get_by_label("Mono").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Default New Path Width").click();
        h.run_steps(2);
        h.get_by_label("5.1").click();
        h.run_steps(2);

        h.get_by_label("Input Path Name").click();
        h.get_by_label("Input Path Name").type_text("In 3");
        h.get_by_label("Add Input Path").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Automatic Device Channels").click();
        h.run_steps(2);
        assert!(h.query_by_label("Add Output Automatically").is_some(), "the automatic action follows the checkbox");
        h.get_by_label("Output Path Name").click();
        h.get_by_label("Output Path Name").type_text("Film");
        h.get_by_label("Add Output Automatically").click();
        h.run_steps(2);

        let session = h.state().engine.session();
        let inputs = soundcraft_model::io_paths::input_paths(&session.edit);
        let input = soundcraft_model::io_paths::find_input(&inputs, "In 3").unwrap();
        assert_eq!((input.first_channel, input.channels), (0, 1), "the mono input default sizes the new path");
        let output = session.outputs.iter().find(|path| path.name == "Film").unwrap();
        assert_eq!(output.format, ChannelFormat::Surround51, "the wide output default sizes the new path");
    }

    #[test]
    fn named_input_paths_offer_generated_mono_subpaths_in_the_panel() {
        let mut h = harness(Session::default());
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Default New Input Width").click();
        h.run_steps(2);
        h.get_by_label("Stereo").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::TextInput, "First Input Channel").click();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.get_by_role_and_label(egui::Role::TextInput, "First Input Channel").type_text("5");
        h.get_by_role_and_label(egui::Role::TextInput, "First Input Channel").click();
        h.get_by_label("Input Path Name").click();
        h.get_by_label("Input Path Name").type_text("In 5-6");
        h.get_by_label("Add Input Path").click();
        h.run_steps(2);
        assert!(h.query_by_label("In 5-6 — 2 ch from channel 5").is_some());
        assert!(h.query_by_label("In 5-6 L — mono subpath of In 5-6 at channel 5").is_some());
        assert!(h.query_by_label("In 5-6 R — mono subpath of In 5-6 at channel 6").is_some());
    }

    #[test]
    fn output_channel_order_is_applied_from_the_panel_without_changing_assignments() {
        let mut session = session_with(&[("Six", 0, ChannelFormat::Surround51)]);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stems"));
        session.track_mut(track).unwrap().mixer.output = Route::Hardware("Six".into());
        soundcraft_model::io_paths::set_output_order(&mut session.edit, "Six", &[2, 0, 1, 5, 4, 3]);
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_label("Apply Channel Order for Six").click();
        h.run_steps(2);
        assert_eq!(
            soundcraft_model::io_paths::output_order(&h.state().engine.session().edit, "Six", 6),
            Some(vec![2, 0, 1, 5, 4, 3]),
            "the field starts from the saved order instead of resetting it"
        );
        h.run_steps(4);
        h.get_by_label("Channel order for Six").click();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.get_by_label("Channel order for Six").type_text("2,1,6,5,4,3");
        h.get_by_label("Apply Channel Order for Six").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert_eq!(soundcraft_model::io_paths::output_order(&session.edit, "Six", 6), Some(vec![1, 0, 5, 4, 3, 2]));
        assert_eq!(session.outputs[0].format, ChannelFormat::Surround51, "the path width stays intact");
        assert_eq!(session.track(track).unwrap().mixer.output, Route::Hardware("Six".into()), "the stored route name does not move");
    }

    #[test]
    fn an_output_path_toggles_active_from_its_setup_row_without_moving_the_route() {
        let mut session = session_with(&[("Cue", 0, ChannelFormat::Stereo), ("Aux", 2, ChannelFormat::Stereo)]);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Click"));
        session.track_mut(track).unwrap().mixer.output = Route::Hardware("Cue".into());
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::CheckBox, "Active output path Cue").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert!(!soundcraft_model::io_paths::output_active(&session.edit, "Cue"));
        assert!(soundcraft_model::io_paths::output_active(&session.edit, "Aux"), "the other path rows keep their own state");
        assert_eq!(session.track(track).unwrap().mixer.output, Route::Hardware("Cue".into()));
        h.get_by_role_and_label(egui::Role::CheckBox, "Active output path Cue").click();
        h.run_steps(2);
        assert!(soundcraft_model::io_paths::output_active(&h.state().engine.session().edit, "Cue"));
    }

    #[test]
    fn opening_a_session_with_missing_routes_opens_the_repair_report() {
        let root = std::env::temp_dir().join(format!("soundcraft-io-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut engine = soundcraft_engine::Engine::default();
        let track = TrackId(engine.execute("track.new", &json!({"name":"Dialogue"})).unwrap()["tracks"][0].as_u64().unwrap());
        let music = TrackId(engine.execute("track.new", &json!({"name":"Music"})).unwrap()["tracks"][0].as_u64().unwrap());
        let send = TrackId(engine.execute("track.new", &json!({"name":"Send"})).unwrap()["tracks"][0].as_u64().unwrap());
        engine.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"stereo"})).unwrap();
        let verb = engine.session().bus_by_name("Verb").unwrap().id;
        engine.execute("track.output", &json!({"tracks":[track],"output":"Missing 5-6","create_bus":false})).unwrap();
        engine.execute("track.output", &json!({"tracks":[music],"output":"Gone 7-8","create_bus":false})).unwrap();
        engine.execute("track.output", &json!({"tracks":[send],"output":"Verb"})).unwrap();
        let path = root.join("Missing.scraft").to_string_lossy().into_owned();
        engine.execute("session.save_as", &json!({"path":path})).unwrap();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("session.open", json!({"path": path})).unwrap();
        assert!(app.ui.show_io_setup, "the open flow brings the routing report up");
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_300.0, 900.0))
            .build_ui_state(|ui, app: &mut SoundApp| io_setup(app, ui.ctx()), app);
        h.run_steps(4);
        assert!(h.query_by_label("Dialogue routes to missing output Missing 5-6").is_some());
        assert!(h.query_by_label("Bus Verb is fed by 1 track(s) but no input returns it").is_some());
        h.get_by_label("Show tracks using Verb").click();
        h.run_steps(2);
        assert_eq!(h.state().bus_users_filter, Some(verb), "the report reveals the bus users for inspection");
        h.get_by_label("Select Music").click();
        h.run_steps(2);
        assert_eq!(h.state().engine.session().edit.selected_tracks, [music], "the report selects the affected track");
        h.get_by_label("Repair Dialogue to Main").click();
        h.run_steps(3);
        assert!(h.query_by_label("Dialogue routes to missing output Missing 5-6").is_none(), "the repaired route clears its warning");
        assert!(h.query_by_label("Music routes to missing output Gone 7-8").is_some(), "another broken route keeps its warning");
        assert_eq!(h.state().engine.session().track(track).unwrap().mixer.output, Route::Main);
        assert_eq!(h.state().engine.session().track(music).unwrap().mixer.output, Route::Hardware("Gone 7-8".into()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn automatic_outputs_follow_the_last_assigned_pair() {
        let mut h = harness(session_with(&[("A 1-2", 0, ChannelFormat::Stereo)]));
        h.run_steps(4);
        h.get_by_label("Automatic Device Channels").click();
        for (name, expected_first) in [("Auto 1", 2), ("Auto 2", 4)] {
            h.get_by_label("Output Path Name").click();
            h.get_by_label("Output Path Name").type_text(name);
            h.run_steps(1);
            h.get_by_label("Add Output Automatically").click();
            h.run_steps(2);
            assert_eq!(h.state().engine.session().outputs.last().map(|path| path.first_channel), Some(expected_first));
        }
        let session = h.state().engine.session();
        assert_eq!(session.outputs[0].first_channel, 0, "the existing pair keeps its channels");
    }

    #[test]
    fn sharing_channels_makes_two_destinations_on_one_pair() {
        let mut h = harness(session_with(&[("A 1-2", 0, ChannelFormat::Stereo), ("B 3-4", 2, ChannelFormat::Stereo)]));
        h.run_steps(4);
        h.get_by_label("New shared path").click();
        h.get_by_label("New shared path").type_text("Stage Cue");
        h.run_steps(1);
        h.get_by_label("Share Physical Channels").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        let shared = session.outputs.iter().find(|path| path.name == "Stage Cue").unwrap();
        assert_eq!((shared.first_channel, shared.format), (0, ChannelFormat::Stereo), "the new path mirrors A 1-2's pair");
        assert_eq!(session.outputs.iter().filter(|path| path.first_channel == 0).count(), 2);
    }

    #[test]
    fn matching_bus_output_and_reset_keep_unrelated_state() {
        let mut session = session_with(&[("Out 1-2", 0, ChannelFormat::Stereo), ("B 3-4", 2, ChannelFormat::Stereo)]);
        let kick = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Kick"));
        session.track_mut(kick).unwrap().mixer.output = Route::Hardware("B 3-4".into());
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_label("Output Path Name").click();
        h.get_by_label("Output Path Name").type_text("Music Bus");
        h.get_by_label("Create Matching Bus").click();
        h.run_steps(1);
        h.get_by_label("Add Output with Matching Bus").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert!(session.outputs.iter().any(|path| path.name == "Music Bus"));
        assert!(session.bus_by_name("Music Bus").is_some(), "the panel creates the matching logical bus");
        h.get_by_label("Restore Output Paths to Defaults").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert_eq!(session.outputs.len(), 1);
        assert_eq!(session.outputs[0].name, "Out 1-2");
        assert!(session.bus_by_name("Music Bus").is_some(), "unrelated buses remain");
        assert_eq!(session.track(kick).unwrap().mixer.output, Route::Main);
    }

    #[test]
    fn playback_engine_maps_recall_through_the_panel() {
        let mut session = session_with(&[("Core 1-2", 0, ChannelFormat::Stereo), ("Core 3-4", 2, ChannelFormat::Stereo)]);
        session.busses.push(soundcraft_model::Bus { id: soundcraft_model::BusId(1), name: "Cue".into(), format: ChannelFormat::Stereo });
        let mut h = harness(session);
        h.run_steps(4);
        h.get_by_label("Recall Engine I/O").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Playback Engine I/O").click();
        h.run_steps(2);
        h.get_by_label("asio").click();
        h.run_steps(1);
        h.get_by_label("Recall Engine I/O").click();
        h.run_steps(2);
        h.get_by_label("Output Path Name").click();
        h.get_by_label("Output Path Name").type_text("Asio 1-2");
        h.get_by_label("Add Stereo Output").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Playback Engine I/O").click();
        h.run_steps(2);
        h.get_by_label("core_audio").click();
        h.run_steps(1);
        h.get_by_label("Recall Engine I/O").click();
        h.run_steps(2);
        assert!(h.state().engine.session().outputs.iter().any(|path| path.name == "Core 1-2"));
        h.get_by_role_and_label(egui::Role::ComboBox, "Playback Engine I/O").click();
        h.run_steps(2);
        h.get_by_label("asio").click();
        h.run_steps(1);
        h.get_by_label("Recall Engine I/O").click();
        h.run_steps(2);
        assert!(h.state().engine.session().outputs.iter().any(|path| path.name == "Asio 1-2"), "the ASIO edit returns on the next switch");
        assert_eq!(h.state().engine.session().busses.iter().map(|bus| bus.name.as_str()).collect::<Vec<_>>(), ["Cue"]);
    }
}

#[cfg(test)]
mod conversion_display_tests {
    use super::width_conversion_notes;
    use crate::SoundApp;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, OutputPath, Route, Session, TrackKind};

    #[test]
    fn conversion_notes_follow_the_engine_report_and_clear_when_matching() {
        let report = json!({"width_conversions": [
            {"track": 1, "output": "Out 1-2", "from": "5.1", "to": "Stereo"},
            {"track": 2, "output": "Out 1-2", "from": "5.1", "to": "Stereo"},
            {"track": 3, "output": "Laptop", "from": "Stereo", "to": "Mono"},
        ]});
        assert_eq!(width_conversion_notes(&report, "Out 1-2"), vec![("5.1".to_string(), "Stereo".to_string(), 2)]);
        assert_eq!(width_conversion_notes(&report, "Laptop"), vec![("Stereo".to_string(), "Mono".to_string(), 1)]);
        let matching = json!({"width_conversions": []});
        assert!(width_conversion_notes(&matching, "Out 1-2").is_empty(), "a matching-width assignment shows no note");
    }

    /// The Setup › I/O panel draws the note the engine reports for a live bus-fed mismatch, and
    /// clears it once the source width matches the output again.
    #[test]
    fn io_setup_shows_and_clears_a_live_width_conversion_note() {
        let mut session = Session::default();
        session.outputs = vec![OutputPath { name: "Wide Out".into(), first_channel: 0, format: ChannelFormat::Stereo }];
        let bus = session.add_bus("Wide Bus", ChannelFormat::Surround51);
        let wide = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Wide"));
        let mixer = &mut session.track_mut(wide).unwrap().mixer;
        mixer.input = Route::Bus(bus);
        mixer.output = Route::Hardware("Wide Out".into());
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.ui.show_io_setup = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1_200.0, 800.0))
            .build_ui_state(|ui, app: &mut SoundApp| super::io_setup(app, ui.ctx()), app);
        h.run_steps(4);
        assert!(h.query_by_label("5.1 to Stereo for 1 track(s)").is_some(), "the panel shows the bus-fed conversion note");
        h.state_mut().engine.session_mut().track_mut(wide).unwrap().mixer.input = Route::Main;
        h.run_steps(3);
        assert!(h.query_by_label("5.1 to Stereo for 1 track(s)").is_none(), "matching widths clear the note");
    }
}

#[cfg(test)]
mod surface_ui_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn the_surface_mapping_selector_applies_the_chosen_control_chart() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("setup.midi_surface", json!({"source":"Fixture console","channel":1,"mapping":"faders"})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(800.0, 400.0))
            .build_ui_state(|ui, app: &mut SoundApp| midi_surface(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Control Surface Mapping").click();
        h.run_steps(3);
        h.get_by_label("Pan").click_accesskit();
        h.run_steps(3);
        let surface = soundcraft_engine::cmd::midi_surfaces(h.state().engine.session()).remove(0);
        assert_eq!((surface.source.as_str(), surface.channel, surface.mapping.as_str()), ("Fixture console", 1, "pan"));
        assert!(h.state_mut().run("setup.midi_surface", json!({"source":"Fixture console","mapping":"unknown"})).is_err());
    }

    #[test]
    fn the_surface_selector_edits_the_chosen_surface_and_leaves_the_others_alone() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run(
            "setup.midi_surface",
            json!({"surfaces":[
                {"source":"Left console","channel":1,"first_strip":0,"strips":8,"mapping":"faders"},
                {"source":"Right console","channel":2,"first_strip":8,"strips":8,"mapping":"faders"}
            ]}),
        )
        .unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(800.0, 400.0))
            .build_ui_state(|ui, app: &mut SoundApp| midi_surface(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Surface").click();
        h.run_steps(3);
        h.get_by_label("Right console · 2").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Control Surface Mapping").click();
        h.run_steps(3);
        h.get_by_label("Pan").click_accesskit();
        h.run_steps(3);
        let surfaces = soundcraft_engine::cmd::midi_surfaces(h.state().engine.session());
        assert_eq!(surfaces.len(), 2, "both surfaces stay bound");
        assert_eq!((surfaces[1].source.as_str(), surfaces[1].mapping.as_str()), ("Right console", "pan"));
        assert_eq!((surfaces[1].first_strip, surfaces[1].strips), (8, 8), "the chosen surface keeps its strip range");
        assert_eq!((surfaces[0].source.as_str(), surfaces[0].mapping.as_str()), ("Left console", "faders"), "the other surface keeps its chart");
    }

    #[test]
    fn the_bank_buttons_move_a_limited_surface_to_the_next_tracks() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        for index in 0..10 {
            app.run("track.new", json!({"name":format!("Track {index}")})).unwrap();
        }
        app.run("setup.midi_surface", json!({"source":"Bank console","strips":8,"first_strip":0})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(900.0, 400.0))
            .build_ui_state(|ui, app: &mut SoundApp| midi_surface(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Button, "Bank Next").click_accesskit();
        h.run_steps(3);
        assert!(h.query_by_label("Bank: Track 8 · Track 9").is_some(), "the panel names the tracks in the new bank");
        let surface = soundcraft_engine::cmd::midi_surfaces(h.state().engine.session()).remove(0);
        assert_eq!((surface.first_strip, surface.strips), (8, 8));
        let session = h.state().engine.session();
        assert_eq!(
            soundcraft_engine::cmd::surface_fader_track(session, &surface, 0),
            session.tracks.get(8).map(|track| track.id),
            "the first strip addresses the first track in the new bank"
        );
        h.get_by_role_and_label(egui::Role::Button, "Bank Previous").click_accesskit();
        h.run_steps(3);
        assert_eq!(soundcraft_engine::cmd::midi_surfaces(h.state().engine.session())[0].first_strip, 0);
        assert!(h.query_by_label("Bank: Track 0 · Track 1 · Track 2 · Track 3 · Track 4 · Track 5 · Track 6 · Track 7").is_some());
    }
}

#[cfg(test)]
mod tracking_dsp_tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_model::{ChannelFormat, TrackKind, tracking_dsp as policy};

    #[test]
    fn tracking_dsp_controls_report_an_unavailable_backend_and_save_the_host_pin() {
        let mut engine = Engine::default();
        let aux = engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Room Return"));
        soundcraft_model::header_selection::set(&mut engine.session_mut().edit, &[aux]);
        let app = SoundApp::new(engine, None, Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(940.0, 720.0))
            .build_ui_state(|ui, app| super::tracking_dsp_controls(app, ui), app);
        h.run_steps(3);
        h.get_by_label("Tracking DSP").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Status, "Tracking DSP is off. Tracks use host processing.");
        h.get_by_role_and_label(egui::Role::CheckBox, "Request DSP for Armed or Monitored Tracks").focus();
        h.step();
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::Status, "No tracking DSP backend is available. Tracks use host processing.");
        h.get_by_label("Keep Room Return on Host Processing").click_accesskit();
        h.run_steps(3);
        h.get_by_label("Room Return · Host processing (kept on host)");
        let session = h.state().engine.session();
        let reopened = soundcraft_model::Session::from_json(&session.to_json().unwrap()).unwrap();
        assert!(reopened.edit.flag(policy::ENABLED));
        assert!(policy::pinned(&reopened, aux));
    }
}

#[cfg(test)]
mod midi_loopback_ui_tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn clock_panel_applies_two_named_loopback_destinations() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("setup.midi_beat_clock", json!({"enabled":true,"destinations":[{"destination":"Prepared port","offset":42}]})).unwrap();
        let mut h = Harness::builder()
            .with_size(vec2(1180.0, 450.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(|ui, app: &mut SoundApp| midi_beat_clock(app, ui), app);
        h.run_steps(2);
        let second = h.get_by_role_and_label(egui::Role::TextInput, "Beat Clock Destination 2");
        second.focus();
        h.run_steps(1);
        h.get_by_role_and_label(egui::Role::TextInput, "Beat Clock Destination 2").type_text("loop-midi:39177");
        h.run_steps(2);
        assert!(
            soundcraft_playback::beat_clock::clock_destinations(h.state().engine.session()).len() == 1,
            "editing does not rewire a live clock before Apply"
        );
        h.get_by_label("Apply Beat Clock Routes").click();
        h.run_steps(2);
        let routed = soundcraft_playback::beat_clock::clock_destinations(h.state().engine.session());
        assert_eq!(routed.iter().map(|r| (r.destination.as_str(), r.offset)).collect::<Vec<_>>(), [("Prepared port", 42), ("loop-midi:39177", 0)]);
    }
}
