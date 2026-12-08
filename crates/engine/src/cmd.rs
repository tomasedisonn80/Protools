//! The command registry. One module per menu area; each exposes `specs()`.

use crate::{Engine, EngineError, Result};
use serde_json::Value;
use soundcraft_model::SessionPosition;
use soundcraft_model::{ClipId, TrackId};
use soundcraft_time::{Range, Samples};
use std::sync::OnceLock;

mod midi_studio;
pub use midi_studio::{MidiStudioProfile, midi_studio_input_alias, midi_studio_profiles};
mod aaf;
mod adm;
mod ara;
mod audio_midi;
mod audiosuite;
mod auto_rename;
mod automation_pattern;
mod beat_anchors;
mod bounce_destination;
mod bounce_presets;
mod bounce_sources;
mod clap;
mod clip;
mod clip_analysis;
mod clip_effect_presets;
mod clip_gain_nudge;
mod clip_groups;
mod clip_list;
mod clip_more;
mod clip_pitch;
mod clip_stretch_input;
mod clip_tempo;
pub(crate) mod clip_warp;
mod drum_pattern;
mod drum_pattern_export;
mod drum_pattern_step;
mod drum_samples;
mod edit;
pub use edit::{GRABBER_SUBTYPES, grabber_subtype, grabber_subtype_id};
pub use edit_gestures::overlap_trim_edges;
mod edit_gestures;
mod edit_more;
mod elastic_transfer;
mod event;
mod event_more;
mod fade_link;
mod fade_offset;
mod field_recorder;
mod file;
mod groove;
mod health;
mod instrument;
mod io_paths;
mod io_profiles;
pub use instrument::{has_instrument_midi_bindings, instrument_midi_bindings};
pub use io_profiles::{OutputAssignment, OutputAssignmentIssue, session_output_map};
mod marker_batch;
mod metering;
mod midi;
mod midi_patch;
mod mix;
mod more_util;
mod options;
mod playlist_groups;
mod plugin_state;
mod preamp;
pub use preamp::linked_preamp;
mod query;
mod room_tone;
pub(crate) mod sampler;
pub mod sampler_macro;
mod score_annotation;
mod setup_more;
pub use setup_more::{
    ExternalTimecodeSpan, MIDI_SURFACE_MAPPINGS, MIDI_SURFACE_PARAMETER_CC, MidiSurfaceBinding, MidiTimecodeFreewheel, MidiTimecodeLoss,
    OnlineRecordPolicy, RecordLocks, external_timecode_offset, external_timecode_span, midi_machine_control, midi_machine_control_output,
    midi_surface, midi_surface_parameter, midi_surfaces, midi_timecode_freewheel, midi_timecode_lock_frames, midi_timecode_source,
    online_record_policy, surface_fader_track,
};
pub(crate) use setup_more::{import_revision_tracks, revision_track_supported};
mod sliced_loop;
mod strip_silence;
mod surround;
mod tab;
mod track;
mod track_bounce;
mod track_more;
mod transcript;
mod transport;
pub(crate) use surround::set_main_format;
pub fn object_transfer_parameter(parameter: &soundcraft_dsp::ParamInfo) -> bool {
    surround::can_map(parameter)
}
pub use transport::{MAX_MONITOR_START_FADE_MS, monitor_start_fade_ms};
pub use transport::{dynamic_playback_range, dynamic_playback_start, midi_machine_control_online, serial_deck_online};
mod video;
mod video_frames;
mod view;
mod view_more;
mod vst3;
mod zoom_toggle;

pub use audio_midi::audio_midi_drop_range;
pub use clip::elastic_ratio;
pub(crate) use clip::loop_fades::loop_fade_original;
pub(crate) use clip::loop_resize::convert_copy_rate as convert_loop_copy_rate;
pub(crate) use clip::loop_resize::original as loop_template_source;
pub use clip::loop_resize::{is_loop_period_edge, is_loop_resize_edge, loop_move_clips};
pub(crate) use clip::{prepare_elastic_clip, warp_original};
pub use clip_analysis::{ELASTIC_ANALYSIS_VIEW, ElasticEvent, elastic_event_threshold, elastic_events};
pub use clip_gain_nudge::point_selected as clip_gain_point_selected;
pub(crate) use clip_groups::composite_span as clip_group_span;
pub use clip_groups::gain::{ClipGroupGain, selected as selected_clip_group_gain};
pub use clip_groups::members as clip_group_members;
pub use clip_groups::trim::is_member as is_clip_group_trim_member;
pub(crate) use clip_groups::trim::retained_sources as trimmed_group_sources;
pub(crate) use clip_pitch::pitch_correction_original;
pub use clip_pitch::selected_pitch_shift;
pub use clip_stretch_input::{MIN_ELASTIC_INPUT_DB, elastic_input_db};
pub(crate) use clip_tempo::workspace_source_tempo;
pub use clip_tempo::{
    ClipSourceBar, ClipSourceMeter, ClipTempoEstimate, ClipTempoInput, declared_clip_meter, declared_clip_tempo, valid_declared_tempo,
};
pub use clip_warp::{ExteriorWarpPreview, ExteriorWarpSegment, WarpAnchor, WarpMap, preview_exterior_warp, warp_map};
pub use event::{marker_has_zoom_layout, marker_is_musical, marker_recall_tracks_enabled};
pub(crate) use event::{project_musical_markers, set_marker_ticks};
pub use event_more::{BeatTrigger, BeatTriggerCollection, MidiChordTrigger, beat_trigger_collection_names, held_chord_name, input_quantize_options};
pub use fade_offset::offset as selected_crossfade_curve_offset;
pub use groove::{GrooveInfo, GrooveSettings, MAX_GROOVE_COMMENT, groove_infos, groove_names};
pub use marker_batch::{MarkerRename, plan_marker_numbering, ruler_markers_in_range};
pub use midi::{MAX_MIDI_KEY_NAME, midi_key_names, trim_note_end_delta, trim_note_start_delta};
pub use midi_patch::{
    Definition as MidiPatchDefinition, NamedBank as MidiNamedBank, Selection as MidiPatchSelection, midi_patch_definitions, midi_patch_selection,
    midi_patch_track,
};
pub(crate) use video::establish_picture_import_rate;
pub(crate) use video::locked_picture_edit;
pub use video::{
    MAX_PICTURE_START_BUFFER, PicturePull, main_video_track, matches_picture_import_rate, picture_import_rate, picture_preview_quality, picture_pull,
    picture_raster, picture_start_buffer, picture_viewing_space, video_edit_locked,
};
pub use view::{secondary_timecode_rate, timecode_at_rate};
pub use view_more::{marker_ruler_name, pinned_tracks_visible, track_marker_visibility};

#[cfg(test)]
mod panic_probe {
    use super::*;
    use crate::cmd;

    pub fn specs() -> Vec<CommandSpec> {
        vec![cmd!(noundo "test.panic_probe", "Panic Probe", [], None, "{}", always, probe)]
    }

    fn probe(e: &mut Engine, p: &Value) -> Result<Value> {
        if p.get("panic").is_none() {
            return Ok(Value::Null);
        }
        e.clipboard.length = 123;
        e.message("probe");
        e.transport_requests.push(crate::TransportRequest::Play);
        e.last_selection = Some((soundcraft_time::Range::new(0, 10), Vec::new()));
        panic!("probe")
    }
}

pub use audiosuite::{audio_process_supports_handles, audio_process_supports_reverse};
pub use automation_pattern::{AutomationPattern, automation_pattern_points};
pub use bounce_destination::{bounce_folder, project_bounce_path};
pub use bounce_presets::{AacBounceRate, BouncePreset, Mp3BounceRate, bounce_preset_names};
pub use bounce_sources::{
    BounceBatch, BounceFileOutcome, BounceFileReport, MAX_BOUNCE_SOURCES, NamedBounceSource, bounce_batch_job, delivery_reports,
    supports_companion_mp3, usable_bounce_source_names,
};
pub use clip::midi_render::midi_render_format;
pub use clip_more::is_looped;
pub use file::{bounce_job, movie_bounce_job};
pub use track::frozen_track_ids;
pub use track_bounce::track_bounce_job;

pub use crate::io::sliced_loop::MAX_FADE_MS as SLICED_LOOP_MAX_FADE_MS;
pub(crate) use edit::remember_selection;
pub use strip_silence::strip_silence_scan;
pub use tab::{MidiTabLane, tab_stop_ahead};
pub use track_more::PresetRecall;
pub use track_more::matching_playlist_takes;
pub use track_more::playlist_assignment_compatible;

pub type Run = fn(&mut Engine, &Value) -> Result<Value>;
/// `Err(reason)` = disabled.
pub type Enabled = fn(&Engine) -> std::result::Result<(), String>;

/// A registered command.
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Menu path, e.g. `["Edit", "Trim"]`; empty = not in menus.
    pub menu: &'static [&'static str],
    pub shortcut: Option<&'static str>,
    /// Human/agent parameter documentation.
    pub params: &'static str,
    pub enabled: Enabled,
    pub run: Run,
    pub journal: bool,
    pub undoable: bool,
    /// Only touches `edit.zoom`, through `Engine::zoom_mut`.
    pub view: bool,
}

/// Serializable description of a command.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CommandInfo {
    pub id: String,
    pub label: String,
    pub menu: Vec<String>,
    pub shortcut: Option<String>,
    pub params: String,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

impl CommandSpec {
    pub fn info(&self, e: &Engine) -> CommandInfo {
        let en = (self.enabled)(e);
        CommandInfo {
            id: self.id.into(),
            label: self.label.into(),
            menu: self.menu.iter().map(ToString::to_string).collect(),
            shortcut: self.shortcut.map(str::to_string),
            params: self.params.into(),
            enabled: en.is_ok(),
            disabled_reason: en.err(),
        }
    }
}

/// `cmd!(id, label, [menu…], shortcut, params, enabled, run)`; `query`/`noundo`/`view` variants.
#[macro_export]
macro_rules! cmd {
    (query $($t:tt)*) => { $crate::cmd!(@spec false, false, false; $($t)*) };
    (noundo $($t:tt)*) => { $crate::cmd!(@spec true, false, false; $($t)*) };
    (view $($t:tt)*) => { $crate::cmd!(@spec false, false, true; $($t)*) };
    (@spec $journal:literal, $undoable:literal, $view:literal; $id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr) => {
        $crate::cmd::CommandSpec { id: $id, label: $label, menu: &[$($m),*], shortcut: $sc, params: $params, enabled: $en, run: $run, journal: $journal, undoable: $undoable, view: $view }
    };
    ($id:literal, $($t:tt)*) => { $crate::cmd!(@spec true, true, false; $id, $($t)*) };
}

pub fn command_specs() -> &'static [CommandSpec] {
    static SPECS: OnceLock<Vec<CommandSpec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        let mut v = Vec::new();
        v.extend(file::specs());
        v.extend(crate::shared_project::specs());
        v.extend(crate::stem_tools::specs());
        v.extend(bounce_presets::specs());
        v.extend(aaf::specs());
        v.extend(adm::specs());
        v.extend(edit::specs());
        v.extend(edit_gestures::specs());
        v.extend(edit_more::specs());
        v.extend(view::specs());
        v.extend(track::specs());
        v.extend(clip::specs());
        v.extend(event::specs());
        v.extend(groove::specs());
        v.extend(mix::specs());
        v.extend(automation_pattern::specs());
        v.extend(options::specs());
        v.extend(transport::specs());
        v.extend(tab::specs());
        v.extend(query::specs());
        v.extend(health::specs());
        v.extend(audiosuite::specs());
        v.extend(audio_midi::specs());
        v.extend(midi::specs());
        v.extend(midi_patch::specs());
        v.extend(view_more::specs());
        v.extend(track_more::specs());
        v.extend(clip_more::specs());
        v.extend(clip_list::specs());
        v.extend(field_recorder::specs());
        v.extend(auto_rename::specs());
        v.extend(event_more::specs());
        v.extend(setup_more::specs());
        v.extend(io_paths::specs());
        v.extend(preamp::specs());
        v.extend(metering::specs());
        v.extend(io_profiles::specs());
        v.extend(clap::specs());
        v.extend(ara::specs());
        v.extend(vst3::specs());
        v.extend(surround::specs());
        v.extend(plugin_state::specs());
        v.extend(instrument::specs());
        v.extend(sampler::specs());
        v.extend(sampler_macro::specs());
        v.extend(drum_samples::specs());
        v.extend(drum_pattern::specs());
        v.extend(drum_pattern_export::specs());
        v.extend(drum_pattern_step::specs());
        v.extend(video::specs());
        v.extend(zoom_toggle::specs());
        v.extend(sliced_loop::specs());
        v.extend(strip_silence::specs());
        v.extend(room_tone::specs());
        v.extend(transcript::specs());
        v.extend(score_annotation::specs());
        v.extend(crate::scene_sketch::specs());
        #[cfg(test)]
        v.extend(panic_probe::specs());
        v
    })
}

pub fn find_command(id: &str) -> Option<&'static CommandSpec> {
    command_specs().iter().find(|c| c.id == id)
}

// ---- enablement --------------------------------------------------------------------------

pub fn always(_: &Engine) -> std::result::Result<(), String> {
    Ok(())
}

pub fn has_tracks(e: &Engine) -> std::result::Result<(), String> {
    if e.session().tracks.is_empty() { Err("the session has no tracks".into()) } else { Ok(()) }
}

pub fn has_selection(e: &Engine) -> std::result::Result<(), String> {
    let s = e.session();
    if s.edit.selected_tracks.is_empty() && s.edit.selected_clips.is_empty() && e.header_tracks().is_empty() {
        Err("nothing is selected".into())
    } else {
        Ok(())
    }
}

pub fn has_range(e: &Engine) -> std::result::Result<(), String> {
    let s = e.session();
    if (s.edit.selected_tracks.is_empty() || s.edit.selection.is_empty()) && s.edit.selected_clips.is_empty() {
        Err("make an edit selection first".into())
    } else {
        Ok(())
    }
}

pub fn can_undo(e: &Engine) -> std::result::Result<(), String> {
    if e.can_undo() { Ok(()) } else { Err("nothing to undo".into()) }
}

pub fn can_redo(e: &Engine) -> std::result::Result<(), String> {
    if e.can_redo() { Ok(()) } else { Err("nothing to redo".into()) }
}

pub fn has_clipboard(e: &Engine) -> std::result::Result<(), String> {
    if e.clipboard.tracks.is_empty() { Err("the clipboard is empty".into()) } else { Ok(()) }
}

// ---- params ------------------------------------------------------------------------------

pub fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams(cmd.to_string(), msg.into())
}

pub fn f64_or(p: &Value, key: &str, d: f64) -> f64 {
    p.get(key).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(d)
}

pub fn f32_or(p: &Value, key: &str, d: f32) -> f32 {
    f64_or(p, key, f64::from(d)) as f32
}

pub fn i64_or(p: &Value, key: &str, d: i64) -> i64 {
    p.get(key).and_then(|v| v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f.round() as i64))).unwrap_or(d)
}

pub fn bool_or(p: &Value, key: &str, d: bool) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(d)
}

pub fn str_param<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

/// Parse a numeric or lettered mixer insert slot.
pub fn insert_slot(value: &Value) -> Option<usize> {
    mix::slot_value(value, soundcraft_model::INSERT_SLOTS)
}

/// Resolve a track from `track` (id number or name) params.
pub fn track_param(e: &Engine, cmd: &str, p: &Value, key: &str) -> Result<Option<TrackId>> {
    let Some(v) = p.get(key) else { return Ok(None) };
    let s = e.session();
    if let Some(n) = v.as_u64() {
        return s.track(TrackId(n)).map(|t| Some(t.id)).ok_or_else(|| bad(cmd, format!("no track with id {n}")));
    }
    if let Some(name) = v.as_str() {
        return s.track_by_name(name).map(|t| Some(t.id)).ok_or_else(|| bad(cmd, format!("no track named `{name}`")));
    }
    Err(bad(cmd, format!("`{key}` must be a track id or name")))
}

/// Tracks to act on: `tracks` (array of ids/names) or `track`, else the selected tracks.
pub fn tracks_param(e: &Engine, cmd: &str, p: &Value) -> Result<Vec<TrackId>> {
    if let Some(arr) = p.get("tracks").and_then(Value::as_array) {
        let s = e.session();
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for v in arr {
            let id = match (v.as_u64(), v.as_str()) {
                (Some(n), _) => s.track(TrackId(n)).map(|t| t.id),
                (_, Some(name)) => s.track_by_name(name).map(|t| t.id),
                _ => None,
            };
            let id = id.ok_or_else(|| bad(cmd, format!("unknown track {v}")))?;
            // Duplicates multiply the work (each entry renders and keeps its own result), so drop
            // repeated ids instead of letting them blow the budget.
            if seen.insert(id) {
                out.push(id);
            }
        }
        return Ok(out);
    }
    if let Some(t) = track_param(e, cmd, p, "track")? {
        return Ok(vec![t]);
    }
    if cmd.starts_with("track.") || cmd.starts_with("mix.") { Ok(e.header_tracks()) } else { Ok(e.target_tracks()) }
}

/// Like `tracks_param` but errors when empty.
pub fn tracks_required(e: &Engine, cmd: &str, p: &Value) -> Result<Vec<TrackId>> {
    let t = tracks_param(e, cmd, p)?;
    if t.is_empty() { Err(bad(cmd, "no tracks: pass `track`/`tracks` or select tracks")) } else { Ok(t) }
}

pub use soundcraft_time::MAX_POSITION;

/// Position from `key`: a number of samples, or `{"seconds": x}`, or a string in the main counter format.
/// Values are clamped to ±[`MAX_POSITION`].
pub fn position_param(e: &Engine, cmd: &str, p: &Value, key: &str) -> Result<Option<Samples>> {
    Ok(position_param_raw(e, cmd, p, key)?.map(|v| v.clamp(-MAX_POSITION, MAX_POSITION)))
}

fn position_param_raw(e: &Engine, cmd: &str, p: &Value, key: &str) -> Result<Option<Samples>> {
    let Some(v) = p.get(key) else { return Ok(None) };
    let s = e.session();
    if let Some(n) = v.as_i64() {
        return Ok(Some(n));
    }
    if let Some(f) = v.as_f64() {
        return Ok(Some(soundcraft_time::to_samples(f)));
    }
    if let Some(secs) = v.get("seconds").and_then(Value::as_f64) {
        return Ok(Some(s.sample_rate.samples(secs)));
    }
    if let Some(minutes) = v.get("minutes").and_then(Value::as_f64) {
        return Ok(Some(s.sample_rate.samples(minutes * 60.0)));
    }
    if let Some(text) = v.as_str() {
        // Try each format, starting with an explicit prefix like "bars:5|1|000".
        let (fmt, body) = match text.split_once(':') {
            Some((f, b)) if soundcraft_time::TimeFormat::from_id(f).is_some() => (soundcraft_time::TimeFormat::from_id(f), b),
            _ => (None, text),
        };
        let fmts: Vec<soundcraft_time::TimeFormat> = match fmt {
            Some(f) => vec![f],
            None => {
                let mut v = vec![s.edit.main_counter];
                v.extend(soundcraft_time::TimeFormat::ALL);
                v
            }
        };
        for f in fmts {
            if let Ok(x) = s.parse_timeline_position(body, f) {
                return Ok(Some(x));
            }
        }
        return Err(bad(cmd, format!("cannot parse position `{text}`")));
    }
    Err(bad(cmd, format!("`{key}` must be samples, {{seconds}}, or a time string")))
}

/// Range from `start`/`end`/`length` params. A missing `start` defaults to the edit selection start;
/// with neither `end` nor `length` either, the whole edit selection is used.
pub fn range_param(e: &Engine, cmd: &str, p: &Value) -> Result<Range> {
    let mut st = if p.get("start").is_some_and(Value::is_null) { None } else { position_param(e, cmd, p, "start")? };
    let en = position_param(e, cmd, p, "end")?;
    let len = position_param(e, cmd, p, "length")?;
    if st.is_none() && (en.is_some() || len.is_some()) {
        st = Some(e.session().edit.selection.start);
    }
    match (st, en, len) {
        (Some(a), Some(b), _) => Ok(Range::new(a, b)),
        (Some(a), None, Some(l)) => Ok(Range::new(a, a.saturating_add(l))),
        (Some(a), None, None) => Ok(Range::point(a)),
        _ => Ok(e.session().edit.selection),
    }
}

pub fn clip_id(p: &Value, cmd: &str) -> Result<ClipId> {
    p.get("clip").and_then(Value::as_u64).map(ClipId).ok_or_else(|| bad(cmd, "`clip` id required"))
}

pub fn clip_ids_param(e: &Engine, p: &Value) -> Vec<ClipId> {
    if let Some(arr) = p.get("clips").and_then(Value::as_array) {
        // Each clip once, in the order given: a repeated id would otherwise be processed (and,
        // for a render, re-rendered into another source) once per repeat.
        let mut seen = std::collections::HashSet::new();
        return arr.iter().filter_map(Value::as_u64).map(ClipId).filter(|id| seen.insert(*id)).collect();
    }
    if let Some(n) = p.get("clip").and_then(Value::as_u64) {
        return vec![ClipId(n)];
    }
    let s = e.session();
    if !s.edit.selected_clips.is_empty() {
        return s.edit.selected_clips.clone();
    }
    // Clips touched by the edit selection on selected tracks.
    let r = s.edit.selection;
    s.tracks
        .iter()
        .filter(|t| s.edit.selected_tracks.contains(&t.id))
        .flat_map(|t| t.clips().iter().filter(move |c| if r.is_empty() { c.range().contains(r.start) } else { c.range().overlaps(&r) }).map(|c| c.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_documented() {
        let mut seen = std::collections::HashSet::new();
        for c in command_specs() {
            assert!(seen.insert(c.id), "duplicate command id {}", c.id);
            assert!(!c.label.is_empty());
            assert!(c.id.contains('.'), "ids are namespaced: {}", c.id);
        }
        assert!(command_specs().len() > 150, "only {} commands", command_specs().len());
    }

    #[test]
    fn every_command_survives_empty_params() {
        // No command may panic with `{}` params on an empty or demo session.
        for demo in [false, true] {
            for c in command_specs() {
                if matches!(c.id, "app.quit") {
                    continue;
                }
                let mut e = if demo { crate::demo::demo_engine() } else { Engine::default() };
                let r = e.execute(c.id, &serde_json::json!({}));
                if let Err(EngineError::Internal(id, msg)) = r {
                    panic!("{id} panicked: {msg}");
                }
            }
        }
    }
}
