//! More Options toggles, the Setup menu (hardware, playback engine, I/O, timecode, click,
//! shortcuts, MIDI setup) and File › Import › Session Data.
use super::{CommandSpec, always, bad, command_specs, str_param, track_param, tracks_param};

use super::more_util::{set_text, store_value, text, text_value, toggle_flag, values_with_prefix};
use crate::{Engine, EngineError, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{BusId, ChannelFormat, ClipContent, EditState, OutputPath, Route, Session, SourceId, Track, TrackId, TrackKind};
use soundcraft_time::Timecode;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

mod external_timecode;
pub use external_timecode::{ExternalTimecodeSpan, external_timecode_span};
mod range_automation;
mod session_attributes;
mod session_folders;
mod session_markers;
mod session_matches;
mod session_placement;
mod session_playlists;
mod surface_layouts;

macro_rules! option {
    ($id:literal, $label:literal, $flag:literal) => {
        cmd!(noundo $id, $label, ["Options"], None, "{value?: bool} (toggles when omitted)", always, |e, p| toggle_flag(e, p, $flag))
    };
}

const MIDI_FILTER_KINDS: [&str; 8] = ["notes", "pitch_bend", "mono_aftertouch", "poly_aftertouch", "program", "cc", "sysex", "realtime"];

const AUDIO_TRACK_LOCK_DISABLED: &str = "options.audio_track_record_lock_disabled";
const TRANSPORT_RECORD_LOCK: &str = "options.transport_record_lock";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordLocks {
    pub audio_tracks: bool,
    pub transport: bool,
}

impl RecordLocks {
    pub fn of(edit: &EditState) -> Self {
        Self { audio_tracks: !edit.flag(AUDIO_TRACK_LOCK_DISABLED), transport: edit.flag(TRANSPORT_RECORD_LOCK) }
    }
}

impl Engine {
    /// Reconcile the runtime arming states after a take has stopped.
    pub fn apply_record_locks_after_stop(&mut self, release_input_on_disarm: bool) {
        let locks = RecordLocks::of(&self.session().edit);
        self.transport.record_ready = locks.transport;
        let armed_audio = |track: &Track| track.kind == TrackKind::Audio && track.mixer.record_arm;
        if !locks.audio_tracks && self.session().tracks.iter().any(armed_audio) {
            for track in self.runtime_session_mut().tracks.iter_mut().filter(|track| armed_audio(track)) {
                track.mixer.record_arm = false;
                if release_input_on_disarm {
                    track.mixer.input_monitor = false;
                }
            }
        }
    }
}

fn record_locks(e: &mut Engine, p: &Value) -> Result<Value> {
    let current = RecordLocks::of(&e.session().edit);
    let option = |key, default| {
        p.get(key).map_or(Ok(default), |value: &Value| value.as_bool().ok_or_else(|| bad("options.record_locks", format!("{key} must be a boolean"))))
    };
    let next = RecordLocks { audio_tracks: option("audio_tracks", current.audio_tracks)?, transport: option("transport", current.transport)? };
    if next != current {
        let flags = &mut e.session_mut().edit.flags;
        for (key, value) in [(AUDIO_TRACK_LOCK_DISABLED, !next.audio_tracks), (TRANSPORT_RECORD_LOCK, next.transport)] {
            if value {
                flags.insert(key.into());
            } else {
                flags.remove(key);
            }
        }
        if !next.transport {
            e.transport.record_ready = false;
        }
    }
    Ok(json!({"audio_tracks": next.audio_tracks, "transport": next.transport}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        option!("options.destructive_punch", "DestructivePunch", "options.destructive_punch"),
        option!("options.transport_online", "Transport Online", "options.transport_online"),
        option!("options.dynamic_transport", "Dynamic Transport", "options.dynamic_transport"),
        option!(
            "options.marker_target_follows_selection",
            "Marker Target Follows First Selected Track",
            "options.marker_target_follows_first_selected_track"
        ),
        cmd!(noundo "options.midi_thru", "MIDI Thru", ["Options"], None,
        "{value?: bool} (toggles when omitted) — monitor live MIDI input", always, |e, p| {
            let edit = &mut e.session_mut().edit;
            let enabled = p.get("value").and_then(Value::as_bool).unwrap_or(!soundcraft_model::midi_thru_enabled(edit));
            soundcraft_model::set_midi_thru_enabled(edit, enabled);
            Ok(json!({"flag": "options.midi_thru", "value": enabled}))
        }),
        option!("options.midi_follow_selection", "Monitor MIDI on Selected Instrument", "options.midi_follow_selection"),
        option!("options.midi_record_bar_bounds", "Fit MIDI Recordings to Bars", "options.midi_record_bar_bounds"),
        option!("options.color_loop_takes", "Color Loop Takes", "options.color_loop_takes"),
        option!("options.record_arm_exclusive", "Exclusive Audio Track Arming", "options.record_arm_exclusive"),
        option!("options.record_half_speed", "Record at Half Speed", "options.record_half_speed"),
        option!("options.auto_spot_clips", "Auto-Spot Clips", "options.auto_spot_clips"),
        option!("options.keyboard_lock", "Edit/Tool Mode Keyboard Lock", "options.edit_tool_mode_keyboard_lock"),
        option!("options.cleanup_empty_support_folders", "Remove Empty Session Subfolders on Close", "options.cleanup_empty_support_folders"),
        option!("options.calibration_mode", "Calibration Mode", "options.calibration_mode"),
        option!("options.midi_live_mode", "MIDI Live Mode", "options.midi_live_mode"),
        cmd!(noundo "options.record_locks", "Record Locks", [], None,
            "{audio_tracks?: bool, transport?: bool} — get or set whether track and transport arming persist after Stop", always, record_locks),
        option!("options.low_latency_monitoring", "Low Latency Monitoring", "options.low_latency_monitoring"),
        cmd!(
            "options.prepare_dpe_tracks",
            "Prepare DPE Tracks",
            ["Options"],
            None,
            "{tracks?} — consolidates each record-armed (or given) audio track into one continuous clip for destructive punch",
            always,
            prepare_dpe
        ),
        cmd!(
            noundo "setup.punch_crossfade",
            "Punch Recording Crossfade Length",
            [],
            None,
            "{length?: samples | {seconds}} (omitted: read) — fades the take only where it meets the punch boundaries",
            always,
            punch_crossfade
        ),
        cmd!(
            noundo "setup.dpe_min_length",
            "Destructive Punch File Length",
            [],
            None,
            "{length?: samples | {seconds} | {minutes}} (omitted: read) — minimum continuous media DestructivePunch prepares for each track",
            always,
            dpe_min_length
        ),
        cmd!(
            noundo "setup.hardware",
            "Hardware...",
            ["Setup"],
            None,
            "{device?: output name, buffer_size?: 16..=8192 or null} — output device and buffer. Applied only in the desktop app (Playback Engine window / ui.audio_device), which returns the open device. Headless stores the request and returns applied: false; buffer_size is null when unset. Any integer in range, not rounded to the window's power-of-two sizes. Sample rate is the session's",
            always,
            |e, p| engine_settings(e, p, "setup.hardware")
        ),
        cmd!(
            noundo "setup.playback_engine",
            "Playback Engine...",
            ["Setup"],
            None,
            "{device?: output name, buffer_size?: 16..=8192 or null, delay_compensation?: bool} — device and buffer as setup.hardware (applied only in the desktop app, or via ui.audio_device); delay_compensation is applied here too. Headless returns applied: false and does not invent a buffer",
            always,
            |e, p| engine_settings(e, p, "setup.playback_engine")
        ),
        cmd!(noundo "setup.disk_allocation", "Disk Allocation...", ["Setup"], None, "{path?: folder or null, track?} — capture folder for the session or one audio track; null resets the override", always, disk_allocation),
        cmd!(query "setup.recording_time", "Available Recording Time", [], None, "{sample_rate?: active capture rate} — estimates available time per armed-track volume", always, recording_time),
        cmd!(noundo "setup.peripherals", "Peripherals...", ["Setup"], None, "{settings?: {name: number|bool|string}} — control surface / sync device settings", always, peripherals),
        cmd!(
            "setup.io",
            "I/O...",
            ["Setup"],
            None,
            "{action?: list|create_bus|rename_bus|delete_bus|set_bus_color|create_output|assign_output|rename_output|delete_output|set_output_color, name?, bus?: ID for rename_bus, new_name?, format?: stereo, first_channel?: 0, color?: [r,g,b]|null}",
            always,
            io_setup
        ),
        cmd!(
            "setup.current_timecode",
            "Current Timecode Position...",
            ["Setup"],
            None,
            "{timecode: 'HH:MM:SS:FF'} — sets the session start so the insertion point reads this timecode",
            always,
            current_timecode
        ),
        cmd!(noundo "setup.current_feet_frames", "Current Feet+Frames Position...", ["Setup"], None, "{feet_frames: 'F+FF'} — the feet+frames reading at the insertion point", always, current_feet_frames),
        cmd!(noundo "setup.external_timecode_offset", "External Timecode Offset...", ["Setup"], None, "{frames?: ±, samples?: ±} — offset applied to incoming timecode", always, |e, p| offset_setting(e, p, "sync.external_offset")),
        cmd!(noundo "setup.video_sync_offset", "Video Sync Offset...", ["Setup"], None, "{frames?: ±, samples?: ±} — offset between audio and video playback", always, |e, p| offset_setting(e, p, "video.sync_offset")),
        cmd!(noundo "setup.audio_pull", "Audio Pull", [], None, "{rate?: nominal|up_0_1|down_0_1} — rate on the next local playback", always, configure_audio_pull),
        cmd!(noundo "setup.clock_override", "Local Clock Override", [], None, "{enabled?: bool, ratio?: 0.5..2.0} — continuous local playback clock ratio", always, configure_clock_override),
        cmd!(noundo "setup.click_countoff", "Click/Countoff...", ["Setup"], None, "{volume_db?: -60..12, accent_note?: 0..127, normal_note?: 0..127, accent_velocity?, normal_velocity?, countoff?: bool, countoff_bars?: 1..16, only_during_record?: bool}", always, click_countoff),
        cmd!(query "setup.keyboard_shortcuts", "Keyboard Shortcuts...", ["Setup"], None, "{filter?} — every command shortcut", always, |_, p| {
            let f = str_param(p, "filter").map(str::to_ascii_lowercase);
            let rows: Vec<Value> = command_specs()
                .iter()
                .filter_map(|c| c.shortcut.map(|sc| (c, sc)))
                .filter(|(c, _)| f.as_ref().is_none_or(|f| c.id.contains(f.as_str()) || c.label.to_ascii_lowercase().contains(f.as_str())))
                .map(|(c, sc)| json!({"id": c.id, "label": c.label, "menu": c.menu.join(" > "), "shortcut": sc}))
                .collect();
            Ok(json!({"shortcuts": rows}))
        }),
        cmd!(noundo "setup.midi_surface", "MIDI Control Surface...", ["Setup", "MIDI"], None, "{source?: port name or null, channel?: 1..16} — bind the open MIDI surface map", always, configure_midi_surface),
        cmd!(
            noundo "setup.midi_surface_parameter",
            "Assign MIDI Surface Parameter",
            [],
            None,
            "{cc: 24..31, binding?: {track, slot, param} or null} — set, clear or query a plug-in control",
            always,
            configure_midi_surface_parameter
        ),
        cmd!(
            noundo "setup.midi_surface_layout_export", "Export Surface Layout", [], None, "{track, slot, path}",
            always, surface_layouts::export
        ),
        cmd!("setup.midi_surface_layout_import", "Import Surface Layout", [], None, "{track, slot, path}", always, surface_layouts::import),
        cmd!(noundo "setup.midi_studio", "MIDI Studio...", ["Setup", "MIDI"], None,
            "{devices?: [names]} — list saved MIDI studio input profiles", always, super::midi_studio::studio),
        cmd!(
            "setup.midi_studio_save_profile",
            "Save MIDI Input Profile",
            [],
            None,
            "{profile: {alias, port, channel?: 1..16|null}, previous_alias?: name}",
            super::midi_studio::not_recording,
            super::midi_studio::save_profile
        ),
        cmd!(
            "setup.midi_studio_remove_profile",
            "Remove MIDI Input Profile",
            [],
            None,
            "{alias}",
            super::midi_studio::not_recording,
            super::midi_studio::remove_profile
        ),
        cmd!(
            "track.midi_studio_input",
            "Use MIDI Input Profile",
            [],
            None,
            "{track, alias}",
            super::midi_studio::not_recording,
            super::midi_studio::bind
        ),
        cmd!(
            noundo "setup.midi_studio_export", "Export MIDI Studio...", ["Setup", "MIDI"], None,
            "{path} — write a portable MIDI Studio configuration", always, super::midi_studio::transfer::export
        ),
        cmd!(
            "setup.midi_studio_import",
            "Import MIDI Studio...",
            ["Setup", "MIDI"],
            None,
            "{path} — restore named MIDI input profiles",
            super::midi_studio::not_recording,
            super::midi_studio::transfer::import
        ),
        cmd!(
            "setup.midi_external_monitor",
            "External MIDI Monitor...",
            ["Setup", "MIDI"],
            None,
            "{monitor?: {enabled, destination, channel:1..16}}",
            always,
            configure_external_midi_monitor
        ),
        cmd!(noundo "setup.midi_beat_clock", "MIDI Beat Clock...", ["Setup", "MIDI"], None, "{enabled?: bool, offset?: samples, destination?: name or null}", always, |e, p| {
            let destination = p.get("destination").map(|value| {
                if value.is_null() {
                    Ok(None)
                } else {
                    value.as_str().map(Some).ok_or_else(|| bad("setup.midi_beat_clock", "destination must be a MIDI port name or null"))
                }
            }).transpose()?;
            let s = e.session_mut();
            if let Some(v) = p.get("enabled").and_then(Value::as_bool) {
                s.edit.set_flag("midi.beat_clock", v);
            }
            store_value(&mut s.edit, p, "offset", "midi.beat_clock.offset", -1e7, 1e7);
            if let Some(destination) = destination {
                set_text(&mut s.edit, "midi.beat_clock.destination", destination);
            }
            Ok(json!({"enabled": s.edit.flag("midi.beat_clock"), "offset": s.edit.value("midi.beat_clock.offset", 0.0), "destination": text(&s.edit, "midi.beat_clock.destination")}))
        }),
        cmd!(noundo "setup.midi_machine_control", "MIDI Machine Control...", ["Setup", "MIDI"], None, "{source?: port name or null, device_id?: 0..127} — receive transport commands from a MIDI port", always, configure_machine_control),
        cmd!(noundo "setup.midi_machine_control_output", "MIDI Machine Control Output", ["Setup", "MIDI"], None,
            "{destination?: port name or null, device_id?: 0..126} — set the addressed output", always, configure_machine_control_output),
        cmd!(noundo "setup.linear_timecode_output", "Linear Timecode Output", [], None,
            "{channel?: positive hardware channel number or null} — send LTC during playback", always, configure_linear_timecode_output),
        cmd!(noundo "setup.midi_timecode_output", "MIDI Timecode Output...", ["Setup", "MIDI"], None, "{destination?: port name or null} — send project timecode to the selected port", always, configure_timecode_output),
        cmd!(noundo "setup.linear_timecode_input", "Linear Timecode Input", [], None,
            "{channel?: positive hardware channel number or null} — choose the LTC input for online transport", always, configure_linear_timecode_input),
        cmd!(noundo "setup.midi_timecode_input", "MIDI Timecode Input...", ["Setup", "MIDI"], None, "{source?: port name or null} — source for online transport", always, configure_timecode_input),
        cmd!(noundo "setup.midi_playback_offset", "Global MIDI Playback Offset", [], None,
        "{samples?: integer} — query or set the session's signed MIDI playback offset in samples", always, |e, p| {
            use soundcraft_mix::{MIDI_GLOBAL_PLAYBACK_OFFSET_KEY, MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT, global_midi_playback_offset};
            if let Some(value) = p.get("samples") {
                let samples = value.as_i64().filter(|samples| (-MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT..=MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT).contains(samples))
                    .ok_or_else(|| bad("setup.midi_playback_offset", "samples must be an integer between -10000000 and 10000000"))?;
                e.session_mut().edit.values.insert(MIDI_GLOBAL_PLAYBACK_OFFSET_KEY.into(), samples as f64);
            }
            Ok(json!({"samples": global_midi_playback_offset(e.session())}))
        }),
        cmd!(noundo "setup.midi_timecode_freewheel", "MIDI Timecode Freewheel", [], None,
            "{frames?: 0–240 (0 disables), on_loss?: stop | disengage} — continue for this many additional frames if the moving source drops out",
            always, configure_midi_timecode_freewheel),
        cmd!(noundo "setup.external_timecode_span", "External Timecode Span", [], None,
            "{start?: timecode|null, end?: timecode|null} — inclusive MIDI Timecode bounds, can cross midnight; both null clears", always, external_timecode::configure),
        cmd!(noundo "setup.midi_timecode_stability", "MIDI Timecode Lock Delay", [], None,
            "{frames?: 0..65535} — consecutive moving reference frames before online playback", always, configure_timecode_stability),
        cmd!(noundo "setup.online_record_policy", "Online Recording Start", [], None,
            "{mode?: manual|at_lock|selected_range} — decide when a record request uses moving MIDI Timecode", always, configure_online_record_policy),
        cmd!(noundo "setup.midi_input_filter", "MIDI Input Filter...", ["Setup", "MIDI"], None, "{filter?: [notes|pitch_bend|mono_aftertouch|poly_aftertouch|program|cc|sysex|realtime], allow?: [...]} — filtered kinds are not recorded", always, midi_filter),
        cmd!(noundo "setup.midi_input_devices", "MIDI Input Devices...", ["Setup", "MIDI"], None, "{enable?: [names], disable?: [names]}", always, midi_inputs),
        cmd!(noundo "setup.transcription_settings", "Transcription Settings...", ["Setup"], None, "{enabled?: bool, language?: 'en'}", always, |e, p| {
            let s = e.session_mut();
            if let Some(v) = p.get("enabled").and_then(Value::as_bool) {
                s.edit.set_flag("transcription.enabled", v);
            }
            if let Some(l) = str_param(p, "language") {
                set_text(&mut s.edit, "transcription.language", Some(l));
            }
            Ok(json!({"enabled": s.edit.flag("transcription.enabled"), "language": text(&s.edit, "transcription.language").unwrap_or_else(|| "en".into())}))
        }),
        cmd!(query "file.session_import_matches", "Review Session Track Matches", [], None, "{path} — previews exact, case-insensitive or ambiguous compatible track names without importing", always, session_matches::preview),
        cmd!(
            "file.import_session_data",
            "Session Data...",
            ["File", "Import"],
            Some("Alt+Shift+I"),
            "{path, tracks?: [names], destination_track?: id|name, track_map?: [{source: donor ID, destination: destination ID}], attributes?: [clips|comments|inserts], playlist_mode?: replace|overlay, media?: copy|link, preserve_track_folders?: false, timecode_mapping?: relative|absolute|specified, destination_timecode?: 'HH:MM:SS:FF'}. track_map imports only the explicitly paired destinations. Pass automation_from and automation_to for a saved automation range, or marker_rulers: [1..5] and marker_offset?: signed samples to import marker rulers only.",
            always,
            import_session_data
        ),
    ]
}

fn punch_crossfade(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "setup.punch_crossfade";
    let before = e.session().edit.value("edit.punch_crossfade_samples", 0.0).max(0.0) as i64;
    let length = match p.get("length") {
        None => before,
        Some(_) => super::position_param(e, CMD, p, "length")?.unwrap_or(0).max(0),
    };
    let values = &mut e.session_mut().edit.values;
    if length == 0 {
        values.remove("edit.punch_crossfade_samples");
    } else {
        values.insert("edit.punch_crossfade_samples".into(), length as f64);
    }
    Ok(json!({"length": length}))
}

fn dpe_min_length(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "setup.dpe_min_length";
    let before = e.session().edit.value("options.dpe_min_length_samples", 0.0).max(0.0) as i64;
    let length = match p.get("length") {
        None => before,
        Some(_) => super::position_param(e, CMD, p, "length")?.unwrap_or(0).max(0),
    };
    let values = &mut e.session_mut().edit.values;
    if length == 0 {
        values.remove("options.dpe_min_length_samples");
    } else {
        values.insert("options.dpe_min_length_samples".into(), length as f64);
    }
    Ok(json!({"length": length}))
}

fn prepare_dpe(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "options.prepare_dpe_tracks";
    let s = e.session();
    let tracks: Vec<TrackId> = if p.get("tracks").is_some() || p.get("track").is_some() {
        tracks_param(e, id, p)?
    } else {
        s.tracks.iter().filter(|t| t.mixer.record_arm).map(|t| t.id).collect()
    };
    let tracks: Vec<TrackId> = tracks.into_iter().filter(|t| s.track(*t).is_some_and(|x| x.kind == TrackKind::Audio)).collect();
    if tracks.is_empty() {
        return Err(bad(id, "record-enable (or pass) the audio tracks to prepare"));
    }
    let min = s.edit.value("options.dpe_min_length_samples", 0.0).max(0.0) as i64;
    let session_end = s.content_end().max(min);
    if session_end <= 0 {
        return Err(bad(id, "there is no audio to prepare"));
    }
    let slop = s.sample_rate.samples(1.0);
    let ends: Vec<(TrackId, i64)> = tracks
        .iter()
        .map(|&t| {
            let own = s.track(t).and_then(|track| track.clips().iter().map(|clip| clip.end()).max()).unwrap_or(0);
            (t, own.saturating_add(slop).max(min).min(session_end))
        })
        .collect();
    if ends.iter().any(|(t, end)| crate::edit::holds_locked(s, *t, soundcraft_time::Range::new(0, *end))) {
        return Err(bad(id, crate::edit::LOCKED_IN_RANGE));
    }
    let mut n = 0;
    for (t, end) in ends {
        if crate::io::consolidate(e, id, t, soundcraft_time::Range::new(0, end))? {
            n += 1;
        }
    }
    e.session_mut().edit.set_flag("options.dpe_prepared", true);
    Ok(json!({"prepared": n}))
}

/// A `buffer_size` argument: absent, cleared (`null`), or an integer in 16..=8192.
enum BufferParam {
    Skip,
    Clear,
    Set(u64),
}

/// Same range as `ui.audio_device`. Out of range and non-numbers error; there is no clamp and no
/// power-of-two rounding (the Playback Engine window lists those sizes, the command keeps the number).
fn buffer_param(id: &str, p: &Value) -> Result<BufferParam> {
    match p.get("buffer_size") {
        None => Ok(BufferParam::Skip),
        Some(Value::Null) => Ok(BufferParam::Clear),
        Some(v) => {
            let n = v.as_u64().filter(|n| (16..=8192).contains(n)).ok_or_else(|| bad(id, "`buffer_size` must be a number in 16..=8192 or null"))?;
            Ok(BufferParam::Set(n))
        }
    }
}

/// `device` as `ui.audio_device`'s `output`: a name, or `null`/empty to clear. Absent leaves it.
fn device_param<'a>(id: &str, p: &'a Value) -> Result<Option<Option<&'a str>>> {
    match p.get("device") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(name)) => Ok(Some((!name.is_empty()).then_some(name.as_str()))),
        Some(_) => Err(bad(id, "`device` must be a string or null")),
    }
}

/// Headless `setup.hardware` / `setup.playback_engine`. Playback never reads `engine.device` or
/// `engine.buffer_size` (only this command does); they are kept so a later call can report the
/// request. The result says `applied: false` and leaves `buffer_size` null until one was stored.
fn engine_settings(e: &mut Engine, p: &Value, id: &str) -> Result<Value> {
    let buffer = buffer_param(id, p)?;
    let device = device_param(id, p)?;
    if id == "setup.playback_engine"
        && let Some(on) = p.get("delay_compensation").and_then(Value::as_bool)
    {
        e.session_mut().edit.delay_compensation = on;
    }
    let s = e.session_mut();
    match buffer {
        BufferParam::Skip => {}
        BufferParam::Clear => {
            s.edit.values.remove("engine.buffer_size");
        }
        BufferParam::Set(n) => {
            s.edit.values.insert("engine.buffer_size".into(), n as f64);
        }
    }
    if let Some(name) = device {
        set_text(&mut s.edit, "engine.device", name);
    }
    // Exact integers only: a hand-edited fraction is not reported as a buffer size.
    let buffer_size = s.edit.values.get("engine.buffer_size").copied().and_then(|v| {
        let n = v as u64;
        (v.is_finite() && (n as f64) == v).then_some(n)
    });
    Ok(json!({
        "applied": false,
        "device": text(&s.edit, "engine.device"),
        "buffer_size": buffer_size,
        "sample_rate": s.sample_rate.hz(),
        "bit_depth": s.bit_depth,
        "delay_compensation": s.edit.delay_compensation,
    }))
}

fn disk_allocation(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "setup.disk_allocation";
    let t = track_param(e, id, p, "track")?;
    if let Some(path) = p.get("path") {
        if e.transport.recording {
            return Err(bad(id, "stop recording before changing disk allocation"));
        }
        if t.is_some_and(|track| !e.session().track(track).is_some_and(|track| track.kind == TrackKind::Audio)) {
            return Err(bad(id, "choose an audio track"));
        }
        // Check the normalized path that will be saved. An empty path clears the override.
        let folder = match path {
            Value::String(path) => Some(text_value(path)),
            Value::Null => None,
            _ => return Err(bad(id, "path must be a folder name or null")),
        };
        if let Some(path) = folder.as_deref().filter(|path| !path.is_empty()) {
            crate::file_access::check_write(path).map_err(EngineError::Io)?;
        }
        crate::io::set_recording_folder(e.session_mut(), t, folder.as_deref());
    }
    let s = e.session();
    let root = crate::io::recording_folder(s, None).unwrap_or("Audio Files");
    let rows: Vec<Value> = s
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .map(|track| {
            let custom = crate::io::recording_folder(s, Some(track.id));
            json!({"track": track.id, "name": track.name, "path": custom.unwrap_or(root), "custom": custom})
        })
        .collect();
    Ok(json!({"root": root, "tracks": rows}))
}

fn recording_time(e: &mut Engine, p: &Value) -> Result<Value> {
    let rate = p
        .get("sample_rate")
        .map(|rate| {
            rate.as_u64()
                .and_then(|rate| u32::try_from(rate).ok())
                .filter(|rate| *rate > 0)
                .ok_or_else(|| bad("setup.recording_time", "sample_rate must be a positive integer"))
        })
        .transpose()?;
    let fallback = if cfg!(target_arch = "wasm32") { std::path::PathBuf::new() } else { std::env::temp_dir() };
    let report = crate::io::recording_time(e, &fallback, rate);
    serde_json::to_value(report).map_err(|error| EngineError::Io(error.to_string()))
}

fn configure_linear_timecode_output(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::linear_timecode::{OUTPUT_CHANNEL_KEY, destination};
    if let Some(channel) = p.get("channel") {
        let selected = if channel.is_null() {
            None
        } else {
            Some(
                channel
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
                    .filter(|&value| value > 0)
                    .ok_or_else(|| bad("setup.linear_timecode_output", "channel must be a positive hardware output number or null"))?,
            )
        };
        let output = &mut e.session_mut().edit.values;
        if let Some(selected) = selected {
            output.insert(OUTPUT_CHANNEL_KEY.into(), f64::from(selected));
        } else {
            output.remove(OUTPUT_CHANNEL_KEY);
        }
    }
    Ok(json!({"channel": destination(e.session())}))
}

fn configure_timecode_output(e: &mut Engine, p: &Value) -> Result<Value> {
    let key = "midi.timecode.output";
    if let Some(destination) = p.get("destination") {
        let destination = if destination.is_null() {
            None
        } else {
            Some(
                destination
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| bad("setup.midi_timecode_output", "destination must be a MIDI port name or null"))?,
            )
        };
        set_text(&mut e.session_mut().edit, key, destination);
    }
    Ok(json!({"destination": text(&e.session().edit, key)}))
}

const TIMECODE_SOURCE: &str = "midi.timecode.source";
const TIMECODE_LOCK_FRAMES: &str = "midi.timecode.lock_frames";

pub fn midi_timecode_lock_frames(session: &Session) -> u16 {
    session.edit.value(TIMECODE_LOCK_FRAMES, 0.0) as u16
}

fn configure_timecode_stability(e: &mut Engine, params: &Value) -> Result<Value> {
    if let Some(frames) = params.get("frames") {
        let frames = frames
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| bad("setup.midi_timecode_stability", "frames must be an integer from 0 to 65535"))?;
        if frames != midi_timecode_lock_frames(e.session()) {
            let values = &mut e.session_mut().edit.values;
            if frames == 0 {
                values.remove(TIMECODE_LOCK_FRAMES);
            } else {
                values.insert(TIMECODE_LOCK_FRAMES.into(), f64::from(frames));
            }
        }
    }
    Ok(json!({"frames":midi_timecode_lock_frames(e.session())}))
}

const MIDI_FREEWHEEL_FRAMES: &str = "sync.midi_freewheel_frames";
const MIDI_FREEWHEEL_DISENGAGE: &str = "sync.midi_freewheel_disengage";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiTimecodeLoss {
    #[default]
    Stop,
    Disengage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct MidiTimecodeFreewheel {
    pub frames: u16,
    pub on_loss: MidiTimecodeLoss,
}

pub fn midi_timecode_freewheel(session: &Session) -> MidiTimecodeFreewheel {
    let frames = session.edit.value(MIDI_FREEWHEEL_FRAMES, 0.0).clamp(0.0, 240.0) as u16;
    let on_loss = if session.edit.flag(MIDI_FREEWHEEL_DISENGAGE) { MidiTimecodeLoss::Disengage } else { MidiTimecodeLoss::Stop };
    MidiTimecodeFreewheel { frames, on_loss }
}

fn configure_midi_timecode_freewheel(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.midi_timecode_freewheel";
    let current = midi_timecode_freewheel(e.session());
    let frames = match p.get("frames") {
        Some(input) => input.as_u64().filter(|&frames| frames <= 240).ok_or_else(|| bad(ID, "choose a freewheel gap from 0 to 240 frames"))? as u16,
        None => current.frames,
    };
    let on_loss = match p.get("on_loss") {
        Some(input) => serde_json::from_value(input.clone()).map_err(|_| bad(ID, "choose stop or disengage"))?,
        None => current.on_loss,
    };
    let next = MidiTimecodeFreewheel { frames, on_loss };
    if next != current {
        let s = e.session_mut();
        if frames == 0 {
            s.edit.values.remove(MIDI_FREEWHEEL_FRAMES);
        } else {
            s.edit.values.insert(MIDI_FREEWHEEL_FRAMES.to_owned(), f64::from(frames));
        }
        s.edit.set_flag(MIDI_FREEWHEEL_DISENGAGE, on_loss == MidiTimecodeLoss::Disengage);
    }
    Ok(json!(next))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnlineRecordPolicy {
    #[default]
    Manual,
    AtLock,
    SelectedRange,
}

impl OnlineRecordPolicy {
    pub const ALL: [Self; 3] = [Self::Manual, Self::AtLock, Self::SelectedRange];
}

const ONLINE_RECORD_POLICY: &str = "sync.online_record_policy";

pub fn online_record_policy(session: &Session) -> OnlineRecordPolicy {
    match session.edit.value(ONLINE_RECORD_POLICY, 0.0) {
        1.0 => OnlineRecordPolicy::AtLock,
        2.0 => OnlineRecordPolicy::SelectedRange,
        _ => OnlineRecordPolicy::Manual,
    }
}

fn configure_online_record_policy(e: &mut Engine, p: &Value) -> Result<Value> {
    let mut mode = online_record_policy(e.session());
    if let Some(value) = p.get("mode") {
        let next =
            serde_json::from_value(value.clone()).map_err(|_| bad("setup.online_record_policy", "choose manual, at_lock or selected_range"))?;
        if next != mode {
            let edit = &mut e.session_mut().edit;
            match next {
                OnlineRecordPolicy::Manual => {
                    edit.values.remove(ONLINE_RECORD_POLICY);
                }
                OnlineRecordPolicy::AtLock => {
                    edit.values.insert(ONLINE_RECORD_POLICY.into(), 1.0);
                }
                OnlineRecordPolicy::SelectedRange => {
                    edit.values.insert(ONLINE_RECORD_POLICY.into(), 2.0);
                }
            }
            mode = next;
        }
    }
    Ok(json!({"mode":mode}))
}

pub fn midi_timecode_source(session: &Session) -> Option<&str> {
    let prefix = "midi.timecode.source=";
    session
        .edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
        .next()
        .and_then(|setting| setting.strip_prefix(prefix))
        .filter(|source| !source.is_empty())
}

/// Signed project-sample correction applied after resolving the incoming address.
pub fn external_timecode_offset(session: &Session) -> soundcraft_time::Samples {
    session.edit.value("sync.external_offset", 0.0) as soundcraft_time::Samples
}

fn configure_linear_timecode_input(e: &mut Engine, params: &Value) -> Result<Value> {
    use soundcraft_model::linear_timecode_input::{INPUT_CHANNEL_KEY, source};
    if let Some(channel) = params.get("channel") {
        let selected = if channel.is_null() {
            None
        } else {
            Some(
                channel
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
                    .filter(|&value| value > 0)
                    .ok_or_else(|| bad("setup.linear_timecode_input", "channel must be a positive hardware input number or null"))?,
            )
        };
        if selected != source(e.session()) {
            let values = &mut e.session_mut().edit.values;
            if let Some(selected) = selected {
                values.insert(INPUT_CHANNEL_KEY.into(), f64::from(selected));
            } else {
                values.remove(INPUT_CHANNEL_KEY);
            }
        }
    }
    Ok(json!({"channel": source(e.session())}))
}

fn configure_timecode_input(e: &mut Engine, p: &Value) -> Result<Value> {
    if let Some(source) = p.get("source") {
        let source = if source.is_null() {
            None
        } else {
            Some(
                source
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| bad("setup.midi_timecode_input", "source must be a MIDI port name or null"))?,
            )
        };
        set_text(&mut e.session_mut().edit, TIMECODE_SOURCE, source);
    }
    Ok(json!({"source": midi_timecode_source(e.session())}))
}

const MACHINE_SOURCE: &str = "midi.machine_control.source";
const MACHINE_DEVICE: &str = "midi.machine_control.device";

/// Configured MIDI Machine Control source and exact device ID. ID 127 selects all-call messages.
pub fn midi_machine_control(session: &Session) -> (Option<&str>, u8) {
    let prefix = "midi.machine_control.source=";
    let edit = &session.edit;
    let source = edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
        .next()
        .and_then(|setting| setting.strip_prefix(prefix))
        .filter(|source| !source.is_empty());
    let device = edit.value(MACHINE_DEVICE, 127.0).clamp(0.0, 127.0) as u8;
    (source, device)
}

fn configure_machine_control(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "setup.midi_machine_control";
    let source = match p.get("source") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => Some(Some(
            value.as_str().map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(command, "source must be a MIDI port name or null"))?,
        )),
    };
    let device = p
        .get("device_id")
        .map(|value| value.as_u64().filter(|id| *id <= 127).ok_or_else(|| bad(command, "device_id must be an integer from 0 to 127")))
        .transpose()?;
    if source.is_some() || device.is_some() {
        let edit = &mut e.session_mut().edit;
        if let Some(source) = source {
            set_text(edit, MACHINE_SOURCE, source);
        }
        if let Some(device) = device {
            edit.values.insert(MACHINE_DEVICE.into(), device as f64);
        }
    }
    let (source, device) = midi_machine_control(e.session());
    Ok(json!({"source": source, "device_id": device}))
}

const MACHINE_OUTPUT: &str = "midi.machine_control.output";
const MACHINE_OUTPUT_DEVICE: &str = "midi.machine_control.output_device";

pub fn midi_machine_control_output(session: &Session) -> (Option<String>, u8) {
    (text(&session.edit, MACHINE_OUTPUT), session.edit.value(MACHINE_OUTPUT_DEVICE, 0.0).clamp(0.0, 126.0) as u8)
}

fn configure_machine_control_output(e: &mut Engine, p: &Value) -> Result<Value> {
    const COMMAND: &str = "setup.midi_machine_control_output";
    let destination = match p.get("destination") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let name = value
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| bad(COMMAND, "destination must be a MIDI port name or null"))?;
            Some(Some(name))
        }
    };
    let device = p
        .get("device_id")
        .map(|value| value.as_u64().filter(|id| *id < 127).ok_or_else(|| bad(COMMAND, "device_id must be between 0 and 126")))
        .transpose()?;
    if destination.is_some() || device.is_some() {
        let edit = &mut e.session_mut().edit;
        if let Some(destination) = destination {
            set_text(edit, MACHINE_OUTPUT, destination);
        }
        if let Some(device) = device {
            edit.values.insert(MACHINE_OUTPUT_DEVICE.into(), device as f64);
        }
    }
    let (destination, device) = midi_machine_control_output(e.session());
    Ok(json!({"destination": destination, "device_id": device}))
}

const SURFACE_SOURCE: &str = "midi.surface.source";
const SURFACE_CHANNEL: &str = "midi.surface.channel";

pub fn midi_surface(session: &Session) -> (Option<&str>, u8) {
    let prefix = "midi.surface.source=";
    let edit = &session.edit;
    let source = edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
        .next()
        .and_then(|setting| setting.strip_prefix(prefix))
        .filter(|source| !source.is_empty());
    (source, edit.value(SURFACE_CHANNEL, 1.0).clamp(1.0, 16.0) as u8)
}

fn configure_midi_surface(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "setup.midi_surface";
    let source = p
        .get("source")
        .map(|source| {
            if source.is_null() {
                Ok(None)
            } else {
                source
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(Some)
                    .ok_or_else(|| bad(command, "source must be a MIDI port name or null"))
            }
        })
        .transpose()?;
    let channel = p
        .get("channel")
        .map(|channel| {
            channel.as_u64().filter(|value| (1..=16).contains(value)).ok_or_else(|| bad(command, "channel must be an integer from 1 to 16"))
        })
        .transpose()?;
    if source.is_some() || channel.is_some() {
        let edit = &mut e.session_mut().edit;
        if let Some(source) = source {
            set_text(edit, SURFACE_SOURCE, source);
        }
        if let Some(channel) = channel {
            edit.values.insert(SURFACE_CHANNEL.into(), channel as f64);
        }
    }
    let (source, channel) = midi_surface(e.session());
    Ok(
        json!({"source": source, "channel": channel, "mapping": {"fader_cc": [16, 17, 18, 19, 20, 21, 22, 23], "parameter_cc": [24, 25, 26, 27, 28, 29, 30, 31], "play_note": 60, "stop_note": 61}}),
    )
}

pub struct MidiSurfaceParameter {
    pub track: TrackId,
    pub slot: usize,
    pub parameter: &'static soundcraft_dsp::ParamInfo,
}

pub const MIDI_SURFACE_PARAMETER_CC: std::ops::RangeInclusive<u8> = 24..=31;

pub fn midi_surface_parameter(session: &Session, cc: u8) -> Option<MidiSurfaceParameter> {
    let saved = text(&session.edit, &surface_layouts::binding_key(cc))?;
    let mut pieces = saved.splitn(4, ':');
    let track = TrackId(pieces.next()?.parse().ok()?);
    let slot: usize = pieces.next()?.parse().ok()?;
    let plugin = pieces.next()?;
    let param = pieces.next()?;
    let insert = session.track(track)?.mixer.inserts.get(slot)?.as_ref()?;
    if insert.plugin != plugin {
        return None;
    }
    let parameter = soundcraft_dsp::plugin_info(plugin)?.param(param)?;
    soundcraft_dsp::insert_automation_eligible(plugin, parameter).then_some(MidiSurfaceParameter { track, slot, parameter })
}

fn configure_midi_surface_parameter(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "setup.midi_surface_parameter";
    let cc = p
        .get("cc")
        .and_then(Value::as_u64)
        .and_then(|cc| u8::try_from(cc).ok())
        .filter(|cc| MIDI_SURFACE_PARAMETER_CC.contains(cc))
        .ok_or_else(|| bad(id, "choose a controller number from 24 to 31"))?;
    if let Some(binding) = p.get("binding") {
        let value = if binding.is_null() {
            None
        } else {
            let (track, slot, insert) = surface_layouts::target(e, id, binding)?;
            let parameter = str_param(binding, "param")
                .and_then(|param| soundcraft_dsp::plugin_info(&insert.plugin)?.param(param))
                .filter(|parameter| soundcraft_dsp::insert_automation_eligible(&insert.plugin, parameter))
                .ok_or_else(|| bad(id, "choose a continuous built-in plug-in parameter"))?;
            Some(surface_layouts::binding(track, slot, &insert.plugin, parameter.id))
        };
        set_text(&mut e.session_mut().edit, &surface_layouts::binding_key(cc), value.as_deref());
    }
    let binding =
        midi_surface_parameter(e.session(), cc).map(|binding| json!({"track": binding.track, "slot": binding.slot, "param": binding.parameter.id}));
    Ok(json!({"cc": cc, "binding": binding}))
}

fn peripherals(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session_mut();
    if let Some(m) = p.get("settings").and_then(Value::as_object) {
        for (k, v) in m.iter().take(256) {
            let key: String = k.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')).take(64).collect();
            if key.is_empty() {
                continue;
            }
            let key = format!("peripherals.{key}");
            match v {
                Value::Bool(b) => s.edit.set_flag(&key, *b),
                Value::Number(n) => {
                    if let Some(x) = n.as_f64().filter(|x| x.is_finite()) {
                        s.edit.values.insert(key, x);
                    }
                }
                Value::String(t) => set_text(&mut s.edit, &key, Some(t)),
                _ => {}
            }
        }
    }
    let flags: Vec<&String> = s.edit.flags.iter().filter(|f| f.starts_with("peripherals.")).collect();
    Ok(json!({"values": values_with_prefix(&s.edit, "peripherals."), "flags": flags}))
}

fn io_state(s: &Session) -> Value {
    use soundcraft_model::route_color::Path;
    let components = |format| soundcraft_model::ambisonic_component_labels(format).collect::<Vec<_>>();
    let buses: Vec<_> = s
        .busses
        .iter()
        .map(|bus| {
            let path = Path::Bus(bus.id);
            json!({"id":bus.id,"name":bus.name,"format":bus.format,"color":path.effective(s),"explicit_color":path.color(&s.edit),
            "ambisonic_components":components(bus.format)})
        })
        .collect();
    let outputs: Vec<_> = s
        .outputs
        .iter()
        .map(|output| {
            json!({"name":output.name,"first_channel":output.first_channel,"format":output.format,"color":Path::Output(&output.name).color(&s.edit),
            "ambisonic_components":components(output.format)})
        })
        .collect();
    let main = s.main_format();
    json!({"busses":buses,"outputs":outputs,"main_output":{"format":main,"ambisonic_components":components(main)}})
}

/// Disconnect every track input, output and send that used bus `bid`.
fn unroute_bus(s: &mut Session, bid: BusId) {
    for t in &mut s.tracks {
        if t.mixer.input == Route::Bus(bid) {
            t.mixer.input = Route::None;
        }
        if t.mixer.output == Route::Bus(bid) {
            t.mixer.output = Route::None;
        }
        for (index, slot) in t.mixer.sends.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|x| x.target == Route::Bus(bid)) {
                *slot = None;
                s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(t.id, index), false);
            }
        }
    }
}

fn io_setup(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::route_color::{Path, rename_output};
    let id = "setup.io";
    let action = str_param(p, "action").unwrap_or("list");
    if action == "list" {
        return Ok(io_state(e.session()));
    }
    let name = if action == "rename_bus"
        && let Some(bus) = p.get("bus")
    {
        let bus = bus.as_u64().map(BusId).ok_or_else(|| bad(id, "`bus` must be a bus ID"))?;
        e.session().bus(bus).ok_or_else(|| bad(id, "the bus is no longer available"))?.name.clone()
    } else {
        str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(id, "`name` required"))?.to_string()
    };
    let new_name = str_param(p, "new_name").map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    let format = match str_param(p, "format") {
        Some(f) => ChannelFormat::from_id(f).ok_or_else(|| bad(id, format!("unknown format `{f}`")))?,
        None => super::io_paths::default_path_format(e.session()),
    };
    let s = e.session_mut();
    match action {
        "create_bus" => {
            if s.bus_by_name(&name).is_some() {
                return Err(bad(id, format!("a bus named `{name}` exists")));
            }
            s.add_bus(&name, format);
        }
        "rename_bus" => {
            let to = new_name.ok_or_else(|| bad(id, "`new_name` required"))?;
            let target = s.bus_by_name(&name).map(|bus| bus.id).ok_or_else(|| bad(id, format!("no bus `{name}`")))?;
            if s.bus_by_name(&to).is_some_and(|bus| bus.id != target) {
                return Err(bad(id, format!("a bus named `{to}` already exists")));
            }
            if let Some(bus) = s.busses.iter_mut().find(|bus| bus.id == target) {
                bus.name = to;
            }
        }
        "delete_bus" => {
            let bid: BusId = s.bus_by_name(&name).map(|b| b.id).ok_or_else(|| bad(id, format!("no bus `{name}`")))?;
            s.busses.retain(|b| b.id != bid);
            soundcraft_model::output_fanout::remove_bus(&mut s.edit, bid);
            Path::Bus(bid).set(&mut s.edit, None);
            unroute_bus(s, bid);
        }
        "create_output" => {
            if s.outputs.iter().any(|o| o.name.eq_ignore_ascii_case(&name)) {
                return Err(bad(id, format!("an output named `{name}` exists")));
            }
            let first = p["first_channel"].as_u64().and_then(|channel| u16::try_from(channel).ok()).unwrap_or(0);
            if usize::from(first) + format.channels() > 1024 {
                return Err(bad(id, "the output assignment must fit channels 1 through 1024"));
            }
            if let Some(other) = super::io_paths::crossing_path(s, first, format, None)
                && !super::io_paths::allow_overlap(p)
            {
                return Err(bad(
                    id,
                    format!(
                        "channels {}-{} cross `{other}`; choose channels inside or outside it, or pass `allow_overlap`",
                        first + 1,
                        first + format.channels() as u16
                    ),
                ));
            }
            s.outputs.push(OutputPath { name, first_channel: first, format });
        }
        "assign_output" => {
            let index =
                s.outputs.iter().position(|output| output.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(id, format!("no output `{name}`")))?;
            let format = s.outputs[index].format;
            let first = p["first_channel"]
                .as_u64()
                .and_then(|channel| u16::try_from(channel).ok())
                .filter(|channel| usize::from(*channel) + format.channels() <= 1024)
                .ok_or_else(|| bad(id, "the output assignment must fit channels 1 through 1024"))?;
            if let Some(other) = super::io_paths::crossing_path(s, first, format, Some(&s.outputs[index].name))
                && !super::io_paths::allow_overlap(p)
            {
                return Err(bad(
                    id,
                    format!(
                        "channels {}-{} cross `{other}`; choose channels inside or outside it, or pass `allow_overlap`",
                        first + 1,
                        first + format.channels() as u16
                    ),
                ));
            }
            s.outputs[index].first_channel = first;
        }
        "rename_output" => {
            let to = new_name.ok_or_else(|| bad(id, "`new_name` required"))?;
            if s.outputs.iter().any(|output| !output.name.eq_ignore_ascii_case(&name) && output.name.eq_ignore_ascii_case(&to)) {
                return Err(bad(id, format!("an output named `{to}` exists")));
            }
            let index = s.outputs.iter().position(|o| o.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(id, format!("no output `{name}`")))?;
            let old = s.outputs[index].name.clone();
            let order = soundcraft_model::io_paths::output_order(&s.edit, &old, s.outputs[index].format.channels());
            let active = soundcraft_model::io_paths::output_active(&s.edit, &old);
            s.outputs[index].name = to.clone();
            soundcraft_model::io_paths::set_output_active(&mut s.edit, &old, true);
            soundcraft_model::io_paths::set_output_active(&mut s.edit, &to, active);
            rename_output(&mut s.edit, &old, &to);
            soundcraft_model::io_paths::remove_output_order(&mut s.edit, &old);
            soundcraft_model::io_paths::remove_output_order(&mut s.edit, &to);
            if let Some(order) = order {
                let order: Vec<u16> = order.into_iter().map(|channel| u16::try_from(channel).unwrap_or(0)).collect();
                soundcraft_model::io_paths::set_output_order(&mut s.edit, &to, &order);
            }
            for t in &mut s.tracks {
                if matches!(&t.mixer.output, Route::Hardware(name) if *name == old) {
                    t.mixer.output = Route::Hardware(to.clone());
                }
                for send in t.mixer.sends.iter_mut().flatten() {
                    if matches!(&send.target, Route::Hardware(name) if *name == old) {
                        send.target = Route::Hardware(to.clone());
                    }
                }
            }
        }
        "delete_output" => {
            let index = s.outputs.iter().position(|o| o.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(id, format!("no output `{name}`")))?;
            let removed = s.outputs.remove(index);
            soundcraft_model::io_paths::set_output_active(&mut s.edit, &removed.name, true);
            soundcraft_model::io_paths::remove_output_order(&mut s.edit, &removed.name);
            Path::Output(&removed.name).set(&mut s.edit, None);
            for track in &mut s.tracks {
                for (slot, send) in track.mixer.sends.iter_mut().enumerate() {
                    if send.as_ref().is_some_and(|send| matches!(&send.target, Route::Hardware(name) if *name == removed.name)) {
                        *send = None;
                        s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(track.id, slot), false);
                        s.edit.set_flag(&soundcraft_model::inactive_send_flag(track.id, slot), false);
                    }
                }
            }
        }
        "set_bus_color" | "set_output_color" => {
            let value = p.get("color").ok_or_else(|| bad(id, "provide one RGB color or null to clear it"))?;
            let color = if value.is_null() {
                None
            } else {
                Some(serde_json::from_value::<[u8; 3]>(value.clone()).map_err(|_| bad(id, "color needs three integers from 0 to 255"))?)
            };
            let path = if action == "set_bus_color" {
                Path::Bus(s.bus_by_name(&name).ok_or_else(|| bad(id, format!("no bus `{name}`")))?.id)
            } else {
                Path::Output(
                    &s.outputs
                        .iter()
                        .find(|output| output.name.eq_ignore_ascii_case(&name))
                        .ok_or_else(|| bad(id, format!("no output `{name}`")))?
                        .name,
                )
            };
            path.set(&mut s.edit, color);
        }
        other => return Err(bad(id, format!("unknown action `{other}`"))),
    }
    Ok(io_state(s))
}

fn current_timecode(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "setup.current_timecode";
    let tc = str_param(p, "timecode").ok_or_else(|| bad(id, "`timecode` required (HH:MM:SS:FF)"))?;
    let tc = Timecode::parse(tc).map_err(|err| bad(id, err.to_string()))?;
    let s = e.session_mut();
    let at = s.edit.selection.start.max(0);
    let abs = tc.to_samples(s.frame_rate, s.sample_rate);
    s.timecode_start = abs.saturating_sub(at).clamp(-soundcraft_time::MAX_POSITION, soundcraft_time::MAX_POSITION);
    Ok(json!({"timecode_start": s.timecode_start, "at": at}))
}

fn current_feet_frames(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "setup.current_feet_frames";
    let text_v = str_param(p, "feet_frames").ok_or_else(|| bad(id, "`feet_frames` required (F+FF)"))?;
    let (ft, fr) = text_v.split_once('+').ok_or_else(|| bad(id, "use F+FF, e.g. 12+08"))?;
    let ft: i64 = ft.trim().parse().map_err(|_| bad(id, "bad feet"))?;
    let fr: i64 = fr.trim().parse().map_err(|_| bad(id, "bad frames"))?;
    if !(0..=10_000_000).contains(&ft) || !(0..16).contains(&fr) {
        return Err(bad(id, "feet must be 0.. and frames 0..15"));
    }
    let s = e.session_mut();
    let at = s.edit.selection.start.max(0);
    use soundcraft_model::SessionPosition;
    let frames_at = s.timebase_rate(soundcraft_time::TimeFormat::FeetFrames).frames_at(at, s.sample_rate);
    let start = ft * 16 + fr - frames_at;
    s.edit.values.insert(soundcraft_model::FEET_FRAMES_START.into(), start as f64);
    Ok(json!({"feet_frames_start": start}))
}

fn offset_setting(e: &mut Engine, p: &Value, key: &str) -> Result<Value> {
    let s = e.session_mut();
    let sr = s.sample_rate;
    let per_frame = s.frame_rate.samples_per_frame(sr);
    if let Some(f) = p.get("frames").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        s.edit.values.insert(key.to_string(), (f.clamp(-10_000.0, 10_000.0) * per_frame).round());
    } else if let Some(n) = p.get("samples").and_then(Value::as_f64).filter(|v| v.is_finite()) {
        let lim = sr.as_f64() * 3600.0;
        s.edit.values.insert(key.to_string(), n.clamp(-lim, lim).round());
    }
    let samples = s.edit.value(key, 0.0);
    Ok(json!({"samples": samples, "frames": samples / per_frame.max(1e-9)}))
}

fn configure_audio_pull(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::audio_pull::AudioPull;
    let mut pull = AudioPull::configured(e.session());
    if let Some(value) = p.get("rate") {
        let selected =
            serde_json::from_value::<AudioPull>(value.clone()).map_err(|_| bad("setup.audio_pull", "choose nominal, up_0_1 or down_0_1"))?;
        if selected != pull {
            selected.configure(e.session_mut());
            pull = selected;
        }
    }
    Ok(json!({"rate":pull,"ratio":pull.ratio()}))
}

fn configure_clock_override(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::clock_override::ClockOverride;
    const ID: &str = "setup.clock_override";
    let current = ClockOverride::of(&e.session().edit);
    let enabled = p.get("enabled").map_or(Ok(current.enabled), |value| value.as_bool().ok_or_else(|| bad(ID, "enabled must be a boolean")))?;
    let ratio = p.get("ratio").map_or(Ok(current.ratio), |value| {
        value.as_f64().filter(|ratio| ClockOverride::LIMITS.contains(ratio)).ok_or_else(|| bad(ID, "ratio must be between 0.5 and 2.0"))
    })?;
    let next = ClockOverride { enabled, ratio };
    if next != current {
        next.apply(&mut e.session_mut().edit);
    }
    Ok(json!({"enabled": next.enabled, "ratio": next.ratio, "effective_ratio": next.playback_ratio()}))
}

fn click_countoff(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session_mut();
    store_value(&mut s.edit, p, "volume_db", "click.volume_db", -60.0, 12.0);
    store_value(&mut s.edit, p, "accent_note", "click.accent_note", 0.0, 127.0);
    store_value(&mut s.edit, p, "normal_note", "click.normal_note", 0.0, 127.0);
    store_value(&mut s.edit, p, "accent_velocity", "click.accent_velocity", 1.0, 127.0);
    store_value(&mut s.edit, p, "normal_velocity", "click.normal_velocity", 1.0, 127.0);
    if let Some(v) = p.get("countoff").and_then(Value::as_bool) {
        s.edit.countoff = v;
    }
    if let Some(b) = p.get("countoff_bars").and_then(Value::as_u64) {
        s.edit.countoff_bars = b.clamp(1, 16) as u32;
    }
    if let Some(v) = p.get("only_during_record").and_then(Value::as_bool) {
        s.edit.set_flag("click.only_during_record", v);
    }
    Ok(json!({
        "volume_db": s.edit.value("click.volume_db", -6.0),
        "accent_note": s.edit.value("click.accent_note", 84.0),
        "normal_note": s.edit.value("click.normal_note", 72.0),
        "accent_velocity": s.edit.value("click.accent_velocity", 127.0),
        "normal_velocity": s.edit.value("click.normal_velocity", 100.0),
        "countoff": s.edit.countoff,
        "countoff_bars": s.edit.countoff_bars,
        "only_during_record": s.edit.flag("click.only_during_record"),
    }))
}

fn kinds(p: &Value, key: &str) -> Vec<&'static str> {
    p.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter_map(|k| MIDI_FILTER_KINDS.iter().copied().find(|x| *x == k)).collect())
        .unwrap_or_default()
}

fn midi_filter(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session_mut();
    for k in kinds(p, "filter") {
        s.edit.set_flag(&format!("midi.filter.{k}"), true);
    }
    for k in kinds(p, "allow") {
        s.edit.set_flag(&format!("midi.filter.{k}"), false);
    }
    let filtered: Vec<&str> = MIDI_FILTER_KINDS.iter().copied().filter(|k| s.edit.flag(&format!("midi.filter.{k}"))).collect();
    Ok(json!({"filtered": filtered}))
}

fn device_key(name: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control() && *c != '=').take(64).collect();
    format!("midi.input.{}", n.trim())
}

fn midi_inputs(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session_mut();
    for (key, on) in [("enable", true), ("disable", false)] {
        for n in p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).take(64).collect::<Vec<_>>()).unwrap_or_default() {
            if !n.trim().is_empty() {
                s.edit.set_flag(&device_key(n), on);
            }
        }
    }
    let enabled: Vec<&str> = s.edit.flags.iter().filter_map(|f| f.strip_prefix("midi.input.")).collect();
    Ok(json!({"enabled": enabled}))
}

fn load_import_document<'a>(p: &'a Value, command: &str) -> Result<(&'a str, Session)> {
    let path = str_param(p, "path").filter(|x| !x.trim().is_empty()).ok_or_else(|| bad(command, "`path` required"))?;
    let text_v = crate::io::read_session_text(path)?;
    let document = Session::from_json(&text_v).map_err(|err| EngineError::Io(format!("{path}: {err}")))?;
    Ok((path, document))
}

fn import_session_data(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "file.import_session_data";
    let preserve_folders = session_folders::requested(p)?;
    let (path, mut other) = load_import_document(p, id)?;
    if p.get("marker_rulers").is_some() || p.get("marker_offset").is_some() {
        return session_markers::import(e, p, &other);
    }
    if p.get("automation_from").is_some() || p.get("automation_to").is_some() {
        if ["timecode_mapping", "destination_timecode", "destination_track", "attributes", "playlist_mode", "track_map"]
            .iter()
            .any(|key| p.get(*key).is_some())
        {
            return Err(bad(id, "Import the saved automation range at its original positions, or import selected track data"));
        }
        return range_automation::import(e, p, &other);
    }
    let link = match p.get("media").map(Value::as_str) {
        None | Some(Some("copy")) => false,
        Some(Some("link")) if !cfg!(target_arch = "wasm32") => true,
        Some(Some("link")) => return Err(bad(id, "Linking donor audio requires the desktop filesystem")),
        _ => return Err(bad(id, "`media` must be `copy` or `link`")),
    };
    crate::no_input::upgrade_legacy_inputs(&mut other);
    if p.get("track_map").is_some() {
        return session_matches::import(e, p, &other, Path::new(path), link);
    }
    let names: Option<Vec<String>> =
        p.get("tracks").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
    let mut picked: Vec<Track> = match &names {
        Some(ns) => {
            let mut v = Vec::new();
            for n in ns {
                v.push(other.track_by_name(n).cloned().ok_or_else(|| bad(id, format!("`{path}` has no track named `{n}`")))?);
            }
            v
        }
        None => other.tracks.iter().filter(|t| t.kind != TrackKind::Master).cloned().collect(),
    };
    if picked.is_empty() {
        return Err(bad(id, "nothing to import"));
    }
    let folders = if preserve_folders {
        picked.sort_by_key(|track| other.track_index(track.id));
        session_folders::FolderImport::capture(&picked)?
    } else {
        session_folders::FolderImport::default()
    };
    let target = track_param(e, id, p, "destination_track")?;
    let attributes = session_attributes::Selection::from_request(p, target)?;
    if let Some(attributes) = attributes {
        attributes.prepare(e.session(), &mut picked, target)?;
    }
    let imports_clips = attributes.is_none_or(|selection| selection.clips);
    if imports_clips {
        session_placement::map_tracks(&mut picked, &other, e.session(), p, attributes.is_none())?;
    } else if p.get("timecode_mapping").is_some() || p.get("destination_timecode").is_some() {
        return Err(bad(id, "Select clips to apply timecode mapping"));
    }
    let needed =
        session_playlists::donor_source_ids(&picked, imports_clips, attributes.is_some_and(|selection| selection.inserts), attributes.is_none());
    let s = e.session_mut();
    let (map, missing) = import_session_sources(s, &other, Path::new(path), &needed, link)?;
    if let Some(attributes) = attributes {
        session_playlists::require_audio(needed.len(), map.len(), &missing)?;
        let donor_ids: Vec<_> = picked.iter().map(|track| track.id).collect();
        let ids = attributes.apply(s, &other, picked, target.as_slice(), &map)?;
        folders.restore(s, &donor_ids.into_iter().zip(ids.iter().copied()).collect());
        return Ok(json!({"tracks": ids, "sources": map.len(), "missing": missing}));
    }
    let out = import_new_tracks(s, &other, picked, &map, folders);
    Ok(json!({"tracks": out, "sources": map.len(), "missing": missing}))
}

pub(crate) fn import_revision_tracks(e: &mut Engine, donor: &Session, path: &Path, selected: &[TrackId]) -> Result<Value> {
    let command = "shared_project.import_revision_tracks";
    if e.transport.recording {
        return Err(bad(command, "stop recording before importing version tracks"));
    }
    let unique: std::collections::BTreeSet<_> = selected.iter().copied().collect();
    if unique.is_empty() || unique.len() != selected.len() {
        return Err(bad(command, "choose one or more distinct tracks"));
    }
    if donor.sample_rate != e.session().sample_rate {
        return Err(bad(command, "the version and destination must use the same sample rate"));
    }
    let picked: Vec<_> = donor.tracks.iter().filter(|track| unique.contains(&track.id) && revision_track_supported(track)).cloned().collect();
    if picked.len() != unique.len() {
        return Err(bad(command, "a selected track is unavailable in this named version"));
    }
    let needed = session_playlists::donor_source_ids(&picked, true, true, true);
    let mut destination = e.session().clone();
    let first_source = destination.sources.len();
    let (sources, missing) = import_session_sources(&mut destination, donor, path, &needed, false)?;
    session_playlists::require_audio(needed.len(), sources.len(), &missing)?;
    // The detached buffers become ordinary managed sources on the next destination save.
    for source in &mut destination.sources[first_source..] {
        source.path.clear();
        source.unsaved = true;
    }
    for &id in sources.values() {
        crate::io::split_source::remove(&mut destination, id);
    }
    let mut picked = picked;
    for track in &mut picked {
        track.frozen = false;
    }
    import_revision_groups(&mut destination, donor, &mut picked);
    for insert in picked.iter_mut().flat_map(|track| track.mixer.inserts.iter_mut().flatten()) {
        insert.sample = insert.sample.and_then(|source| sources.get(&source.0).copied());
    }
    let tracks = import_new_tracks(&mut destination, donor, picked, &sources, session_folders::FolderImport::default());
    *e.session_mut() = destination;
    Ok(json!({"tracks":tracks,"sources":sources.len()}))
}

fn import_revision_groups(destination: &mut Session, donor: &Session, tracks: &mut [Track]) {
    use soundcraft_model::clip_group::{FADE_IN_PREFIX, FADE_OUT_PREFIX, GAIN_PREFIX, PARENT_PREFIX, RANGE_PREFIX, lineage};

    let groups: std::collections::BTreeSet<_> = tracks
        .iter()
        .flat_map(|track| track.playlists.iter().flat_map(|playlist| &playlist.clips))
        .filter_map(|clip| clip.group)
        .flat_map(|group| lineage(&donor.edit, group))
        .collect();
    let remapped: BTreeMap<_, _> = groups.into_iter().map(|group| (group, destination.alloc())).collect();
    for (&old, &new) in &remapped {
        for prefix in [RANGE_PREFIX, FADE_IN_PREFIX, FADE_OUT_PREFIX, GAIN_PREFIX] {
            let key = format!("{prefix}{old}=");
            if let Some(value) = donor.edit.flags.range(key.clone()..).next().and_then(|entry| entry.strip_prefix(&key)) {
                destination.edit.flags.insert(format!("{prefix}{new}={value}"));
            }
        }
        if let Some(parent) = lineage(&donor.edit, old).nth(1).and_then(|parent| remapped.get(&parent)) {
            destination.edit.flags.insert(format!("{PARENT_PREFIX}{new}={parent}"));
        }
    }
    for clip in tracks.iter_mut().flat_map(|track| track.playlists.iter_mut().flat_map(|playlist| &mut playlist.clips)) {
        clip.group = clip.group.and_then(|group| remapped.get(&group).copied());
    }
}

pub(crate) fn revision_track_supported(track: &Track) -> bool {
    !matches!(track.kind, TrackKind::Master | TrackKind::Video)
        && track.playlists.iter().flat_map(|playlist| &playlist.clips).all(|clip| !matches!(clip.content, ClipContent::Video { .. }))
}

fn import_new_tracks(
    s: &mut Session,
    other: &Session,
    picked: Vec<Track>,
    sources: &BTreeMap<u64, SourceId>,
    folders: session_folders::FolderImport,
) -> Vec<TrackId> {
    let folder_buses = folders.import_buses(s, other);
    let mut out = Vec::new();
    let mut imported_tracks = BTreeMap::new();
    // The donor's Auto Rename schemes come along under new keys, shared as they were.
    let mut names = BTreeMap::new();
    for mut tr in picked {
        let donor_id = tr.id;
        tr.id = TrackId(s.alloc());
        imported_tracks.entry(donor_id).or_insert(tr.id);
        tr.name = s.unique_track_name(&tr.name);
        tr.folder = None;
        tr.mixer.vca = None;
        session_playlists::remap_clips(s, other, &mut tr, sources, &mut names);
        // The donor's source ids mean nothing here: remap the sample, or drop it when it didn't come along.
        if let Some(ins) = tr.instrument.as_mut() {
            ins.sample = ins.sample.and_then(|sid| sources.get(&sid.0).copied());
            let pads: Vec<_> = soundcraft_model::drum_samples::drum_samples(ins).collect();
            for (layer, sample) in pads {
                soundcraft_model::drum_samples::set_drum_sample(
                    ins,
                    layer,
                    sources.get(&sample.source.0).map(|&source| soundcraft_model::drum_samples::DrumSample { source, ..sample }),
                );
            }
        }
        // Busses are matched by name (created when missing).
        let remap = |s: &mut Session, r: &Route| -> Route {
            match r {
                Route::Bus(b) => match folder_buses.get(b) {
                    Some(mapped) => Route::Bus(*mapped),
                    None => other.bus(*b).map_or(Route::None, |ob| Route::Bus(s.add_bus(&ob.name, ob.format))),
                },
                x => x.clone(),
            }
        };
        tr.mixer.input = remap(s, &tr.mixer.input);
        tr.mixer.output = remap(s, &tr.mixer.output);
        for slot in tr.mixer.sends.iter_mut().flatten() {
            slot.target = remap(s, &slot.target);
        }
        let pos = s.tracks.iter().position(|t| t.kind == TrackKind::Master).unwrap_or(s.tracks.len());
        out.push(tr.id);
        s.tracks.insert(pos, tr);
    }
    folders.restore(s, &imported_tracks);
    super::playlist_groups::import(s, other, &imported_tracks);
    s.edit.selected_tracks.clone_from(&out);
    out
}

fn import_session_sources(
    s: &mut Session,
    other: &Session,
    path: &Path,
    needed: &[SourceId],
    link: bool,
) -> Result<(std::collections::BTreeMap<u64, SourceId>, Vec<String>)> {
    let sr = s.sample_rate.hz();
    let mut files = crate::io::DecodedFiles::new();
    let mut map: std::collections::BTreeMap<u64, SourceId> = Default::default();
    let mut missing = Vec::new();
    for &sid in needed {
        let Some(src) = other.source(sid) else {
            if link {
                return Err(bad("file.import_session_data", format!("The donor has no audio source with ID {sid}")));
            }
            continue;
        };
        let mut ns = src.clone();
        ns.id = SourceId(s.alloc());
        if link {
            if crate::io::split_source::channel_paths(other, src).is_some() {
                return Err(bad("file.import_session_data", "Split-mono donor audio requires Copy media"));
            }
            crate::io::native_source::import_link(s, other, src, &mut ns, path)?;
        } else if let Some(paths) = crate::io::split_source::channel_paths(other, src) {
            let files = crate::io::split_source::resolve(&paths, path)?;
            let (audio, _) = crate::io::split_source::load(&files, sr)?;
            ns.frames = audio.frames() as u64;
            ns.sample_rate = sr;
            ns.unsaved = false;
            let paths: Vec<_> = files.iter().map(|file| file.to_string_lossy().into_owned()).collect();
            ns.path.clone_from(&paths[0]);
            crate::io::split_source::set_paths(s, ns.id, &paths)?;
            s.pool.insert(ns.id, Arc::new(soundcraft_model::SourceAudio::new(audio)));
        } else {
            copy_imported_audio(s, &mut ns, path, &mut files, &mut missing);
        }
        map.insert(src.id.0, ns.id);
        s.sources.push(ns);
    }
    Ok((map, missing))
}

fn copy_imported_audio(
    session: &mut Session,
    source: &mut soundcraft_model::Source,
    path: &Path,
    files: &mut crate::io::DecodedFiles,
    missing: &mut Vec<String>,
) {
    let rate = session.sample_rate.hz();
    source.unsaved = false;
    let file = match crate::io::stored_path(&source.path, path) {
        Ok(file) => file,
        Err(why) => {
            missing.push(format!("{}: {why}", source.path));
            return;
        }
    };
    source.path = file.to_string_lossy().into_owned();
    match crate::io::decode_file(files, &file, rate) {
        Ok(audio) => {
            source.frames = audio.buffer.frames() as u64;
            source.sample_rate = rate;
            source.unsaved = true;
            session.pool.insert(source.id, audio);
        }
        Err(_) => missing.push(source.path.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn option_flags_toggle() {
        let mut e = Engine::default();
        assert_eq!(e.execute("options.midi_thru", &json!({})).unwrap()["value"], false);
        assert!(!soundcraft_model::midi_thru_enabled(&e.session().edit));
        e.execute("options.midi_thru", &json!({"value": true})).unwrap();
        assert!(soundcraft_model::midi_thru_enabled(&e.session().edit));
    }

    #[test]
    fn destructive_punch_preparation_pads_to_the_configured_minimum_and_blocks_short_arming() {
        use soundcraft_model::{ChannelFormat, Clip, ClipContent, FileFormat, TrackKind};
        let mut e = Engine::default();
        let track = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Punch"));
        let s = e.session_mut();
        let source = crate::io::add_source(
            s,
            "Tone",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 96_000]] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Tone", source, 0, 96_000, 96_000);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);

        assert_eq!(
            e.execute("setup.dpe_min_length", &json!({"length":{"minutes":0.5}})).unwrap()["length"],
            1_440_000,
            "minutes convert to the session sample rate"
        );
        e.execute("setup.dpe_min_length", &json!({"length":480_000})).unwrap();
        e.execute("options.destructive_punch", &json!({"value":true})).unwrap();
        let error = e.execute("mix.record_arm", &json!({"tracks":[track],"value":true})).unwrap_err().to_string();
        assert!(error.contains("prepare DestructivePunch media"), "a short source is reported before arming: {error}");

        e.execute("options.prepare_dpe_tracks", &json!({"tracks":[track]})).unwrap();
        e.execute("mix.record_arm", &json!({"tracks":[track],"value":true})).unwrap();
        let clip = e.session().track(track).unwrap().playlist().unwrap().clips.first().unwrap();
        assert_eq!(clip.length, 480_000, "preparation pads to the ten-second minimum");
        let ClipContent::Audio { source, .. } = &clip.content else { panic!("audio clip") };
        let audio = &e.session().pool.get(*source).unwrap().buffer.channels[0];
        assert_eq!(audio.len(), 480_000);
        assert!(audio[0].abs() < 1e-6, "the padded lead-in is silence");
        assert!((audio[96_000] - 0.25).abs() < 1e-6, "the original audio stays at its position");
    }

    #[test]
    fn recording_time_is_a_read_only_report() {
        let mut e = Engine::default();
        let before = e.session_arc();
        let revision = e.revision;
        let report = e.execute("setup.recording_time", &json!({"sample_rate": 96_000})).unwrap();
        assert_eq!(report["sample_rate"], 96_000);
        assert_eq!(report["volumes"], json!([]));
        assert!(std::sync::Arc::ptr_eq(&before, &e.session_arc()));
        assert_eq!(e.revision, revision);
        assert!(e.journal.is_empty());
    }

    #[test]
    fn output_channel_orders_follow_rename_and_disappear_with_the_path() {
        let mut e = Engine::default();
        e.session_mut().outputs = vec![OutputPath { name: "Six".into(), first_channel: 0, format: ChannelFormat::Surround51 }];
        e.execute("setup.io_output_order", &json!({"name":"Six","order":[2,0,1,5,4,3]})).unwrap();
        e.execute("setup.io", &json!({"action":"rename_output","name":"Six","new_name":"Film"})).unwrap();
        assert_eq!(soundcraft_model::io_paths::output_order(&e.session().edit, "Film", 6), Some(vec![2, 0, 1, 5, 4, 3]));
        e.execute("setup.io", &json!({"action":"delete_output","name":"Film"})).unwrap();
        assert_eq!(soundcraft_model::io_paths::output_order(&e.session().edit, "Film", 6), None);

        let mut stale = Engine::default();
        stale.session_mut().outputs = vec![OutputPath { name: "Six".into(), first_channel: 0, format: ChannelFormat::Surround51 }];
        soundcraft_model::io_paths::set_output_order(&mut stale.session_mut().edit, "Film", &[2, 0, 1, 5, 4, 3]);
        stale.execute("setup.io", &json!({"action":"rename_output","name":"Six","new_name":"Film"})).unwrap();
        assert_eq!(
            soundcraft_model::io_paths::output_order(&stale.session().edit, "Film", 6),
            None,
            "a leftover order for the destination name does not apply to the renamed path"
        );
    }

    #[test]
    fn io_bus_lifecycle() {
        let mut e = crate::demo::demo_engine();
        e.execute("setup.io", &json!({"action": "create_bus", "name": "Drums"})).unwrap();
        e.execute("setup.io", &json!({"action": "rename_bus", "name": "Verb", "new_name": "Hall"})).unwrap();
        assert!(e.session().bus_by_name("Hall").is_some());
        e.execute("setup.io", &json!({"action": "delete_bus", "name": "Hall"})).unwrap();
        assert!(
            e.session().tracks.iter().all(|t| t
                .mixer
                .sends
                .iter()
                .flatten()
                .all(|s| matches!(s.target, Route::None | Route::Main | Route::Hardware(_))))
        );
        assert!(e.session().tracks.iter().all(|t| {
            !matches!(t.mixer.input, Route::Bus(_))
                || e.session()
                    .bus(match t.mixer.input {
                        Route::Bus(b) => b,
                        _ => BusId(0),
                    })
                    .is_some()
        }));
        e.execute("setup.io", &json!({"action": "create_output", "name": "Out 3-4", "first_channel": 2})).unwrap();
        assert_eq!(e.session().outputs.len(), 2);
        assert!(e.execute("setup.io", &json!({"action": "nope", "name": "x"})).is_err());
        assert!(e.can_undo());
    }

    #[test]
    fn current_timecode_sets_start() {
        let mut e = Engine::default();
        e.execute("edit.select", &json!({"start": 48_000})).unwrap();
        e.execute("setup.current_timecode", &json!({"timecode": "01:00:00:00"})).unwrap();
        let s = e.session();
        let shown = s.format_position(48_000, soundcraft_time::TimeFormat::Timecode);
        assert_eq!(shown, "01:00:00:00");
    }

    #[test]
    fn current_timecode_out_of_range_is_clamped() {
        use soundcraft_time::MAX_POSITION;
        for tc in ["-9223372036854775807:00:00:00", "9999999:00:00:00"] {
            let mut e = Engine::default();
            e.execute("edit.select", &json!({"start": 48_000})).unwrap();
            e.execute("setup.current_timecode", &json!({"timecode": tc})).unwrap();
            let start = e.session().timecode_start;
            assert!((-MAX_POSITION..=MAX_POSITION).contains(&start), "{tc}: start {start}");
            let reloaded = Session::from_json(&e.session().to_json().unwrap()).unwrap();
            assert_eq!(reloaded.timecode_start, start, "{tc}");
        }
    }

    #[test]
    fn click_countoff_settings() {
        let mut e = Engine::default();
        let r = e.execute("setup.click_countoff", &json!({"volume_db": -12.0, "countoff_bars": 4, "countoff": true})).unwrap();
        assert_eq!(r["volume_db"], -12.0);
        assert_eq!(e.session().edit.countoff_bars, 4);
        assert!(e.session().edit.countoff);
    }

    #[test]
    fn shortcuts_listed() {
        let mut e = Engine::default();
        let r = e.execute("setup.keyboard_shortcuts", &json!({})).unwrap();
        assert!(r["shortcuts"].as_array().unwrap().iter().any(|x| x["id"] == "edit.undo"));
    }

    #[test]
    fn engine_and_midi_settings() {
        let mut e = Engine::default();
        let r = e.execute("setup.playback_engine", &json!({"buffer_size": 300, "device": "Interface"})).unwrap();
        assert_eq!(r["applied"], false);
        assert_eq!(r["buffer_size"], 300);
        assert_eq!(r["device"], "Interface");
        let r = e.execute("setup.midi_input_filter", &json!({"filter": ["sysex", "bogus"]})).unwrap();
        assert_eq!(r["filtered"], json!(["sysex"]));
        let r = e.execute("setup.midi_input_devices", &json!({"enable": ["Keys"]})).unwrap();
        assert_eq!(r["enabled"], json!(["Keys"]));
        let r = e.execute("setup.video_sync_offset", &json!({"frames": 2})).unwrap();
        assert_eq!(r["samples"], 3200.0);
    }

    #[test]
    fn playback_engine_does_not_pretend_the_device_changed() {
        let mut e = Engine::default();
        let r = e.execute("setup.playback_engine", &json!({})).unwrap();
        assert_eq!(r["applied"], false);
        assert!(r["buffer_size"].is_null(), "no invented default buffer: {r}");
        assert!(r["device"].is_null());
        assert_eq!(r["delay_compensation"], true, "the session default, not a device claim");

        let r = e.execute("setup.hardware", &json!({"buffer_size": 300, "device": "Interface"})).unwrap();
        assert_eq!(r["applied"], false);
        assert_eq!(r["buffer_size"], 300, "kept, not rounded to a power of two");
        assert_eq!(r["device"], "Interface");
        assert_eq!(e.session().edit.value("engine.buffer_size", -1.0), 300.0);

        let r = e.execute("setup.playback_engine", &json!({"delay_compensation": false})).unwrap();
        assert_eq!(r["applied"], false);
        assert_eq!(r["delay_compensation"], false);
        assert_eq!(r["buffer_size"], 300, "delay compensation does not clear a stored buffer");
        assert!(!e.session().edit.delay_compensation);

        let err = e.execute("setup.playback_engine", &json!({"buffer_size": 8, "delay_compensation": true, "device": "Other"})).unwrap_err();
        assert!(err.to_string().contains("16..=8192"), "{err}");
        assert!(!e.session().edit.delay_compensation, "an invalid buffer changes nothing");
        assert_eq!(e.session().edit.value("engine.buffer_size", -1.0), 300.0);
        assert_eq!(text(&e.session().edit, "engine.device").as_deref(), Some("Interface"));
        assert!(e.execute("setup.hardware", &json!({"buffer_size": "big"})).is_err());

        let err = e.execute("setup.playback_engine", &json!({"device": 42, "delay_compensation": true})).unwrap_err();
        assert!(err.to_string().contains("`device` must be a string or null"), "{err}");
        assert!(!e.session().edit.delay_compensation, "an invalid device changes nothing");
        assert_eq!(text(&e.session().edit, "engine.device").as_deref(), Some("Interface"));

        let r = e.execute("setup.hardware", &json!({"buffer_size": null, "device": ""})).unwrap();
        assert_eq!(r["applied"], false);
        assert!(r["buffer_size"].is_null());
        assert!(r["device"].is_null());
    }

    #[test]
    fn import_session_data_brings_tracks_and_audio() {
        let dir = std::env::temp_dir().join(format!("sc-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("donor.scraft").to_string_lossy().into_owned();
        let mut donor = crate::demo::demo_engine();
        crate::io::save_session(&mut donor, &path).unwrap();
        let mut e = Engine::default();
        let r = e.execute("file.import_session_data", &json!({"path": path, "tracks": ["Kick", "Keys"]})).unwrap();
        assert_eq!(r["tracks"].as_array().unwrap().len(), 2);
        assert_eq!(r["missing"], json!([]));
        let kick = e.session().track_by_name("Kick").unwrap();
        let src = kick.clips()[0].source().unwrap();
        assert!(e.session().pool.get(src).is_some());
        assert_eq!(e.session().track_by_name("Keys").unwrap().clips().len(), 1);
        assert!(e.execute("file.import_session_data", &json!({"path": path, "tracks": ["Nope"]})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_session_data_brings_auto_rename_schemes_under_new_keys() {
        let dir = std::env::temp_dir().join(format!("sc-import-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("donor.scraft").to_string_lossy().into_owned();
        let mut donor = crate::demo::demo_engine();
        let kick: Vec<_> = donor.session().track_by_name("Kick").unwrap().clips().iter().map(|c| c.id.0).collect();
        donor.execute("clip.auto_rename", &json!({"clips": kick, "name": "Hit", "number": 5})).unwrap();
        crate::io::save_session(&mut donor, &path).unwrap();
        let mut e = crate::demo::demo_engine();
        let bass = e.session().track_by_name("Bass").unwrap().clips()[0].id;
        e.execute("clip.auto_rename", &json!({"clips": [bass], "name": "Low"})).unwrap();
        e.execute("file.import_session_data", &json!({"path": path, "tracks": ["Kick"]})).unwrap();
        let s = e.session();
        assert_eq!(s.auto_names.len(), 2, "the donor's scheme comes in beside this session's");
        let imported = s.tracks.iter().rfind(|t| t.name.starts_with("Kick")).unwrap();
        let keys: std::collections::BTreeSet<_> = imported.clips().iter().map(|c| c.auto_name).collect();
        assert_eq!(keys.len(), 1, "the imported clips still share one scheme");
        let key = keys.into_iter().next().flatten().unwrap();
        assert_eq!((s.auto_names[&key].name.as_str(), s.auto_names[&key].number), ("Hit", 5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_session_data_brings_a_samplers_sample() {
        let dir = std::env::temp_dir().join(format!("sc-import-sampler-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("hit.wav");
        let buf = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 4_800]] };
        std::fs::write(&wav, craft_audio::encode(&buf, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
        let mut donor = Engine::default();
        donor.execute("track.new", &json!({"count": 1, "name": "Pads", "kind": "instrument"})).unwrap();
        donor.execute("mix.sampler_load", &json!({"track": "Pads", "path": wav.to_string_lossy()})).unwrap();
        let path = dir.join("donor.scraft").to_string_lossy().into_owned();
        crate::io::save_session(&mut donor, &path).unwrap();
        let mut e = crate::demo::demo_engine();
        e.execute("file.import_session_data", &json!({"path": path, "tracks": ["Pads"]})).unwrap();
        let sample = e.session().track_by_name("Pads").and_then(|t| t.instrument.as_ref()).and_then(|i| i.sample).unwrap();
        let src = e.session().source(sample).unwrap();
        assert_eq!(src.name, "hit");
        assert!(e.session().pool.get(sample).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn configure_external_midi_monitor(engine: &mut Engine, params: &Value) -> Result<Value> {
    const COMMAND: &str = "setup.midi_external_monitor";
    if let Some(value) = params.get("monitor") {
        let monitor: soundcraft_model::MidiExternalMonitor =
            serde_json::from_value(value.clone()).map_err(|error| bad(COMMAND, error.to_string()))?;
        if !soundcraft_model::set_midi_external_monitor(engine.session_mut(), &monitor) {
            return Err(bad(COMMAND, "choose a MIDI destination and channel 1–16"));
        }
    }
    Ok(json!({"monitor": soundcraft_model::midi_external_monitor(engine.session())}))
}
