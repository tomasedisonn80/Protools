//! Mixer, insert, send and automation commands.
use super::{
    CommandSpec, always, bad, bool_or, f32_or, has_range, has_selection, has_tracks, i64_or, position_param, range_param, str_param, track_param,
    tracks_required,
};

use crate::{Engine, EngineError, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{
    AUTOMATION_SUSPENDED, AutoParam, AutomationLane, AutomationMode, AutomationWriteType, BusId, INSERT_SLOTS, Insert, SEND_SLOTS, SendSlot, Session,
    TrackId, TrackKind, plugin_automation_arm_flag, plugin_automation_arm_prefix, plugin_automation_protected_flag, plugin_automation_write_enabled,
    sidechain,
};

mod convolution;
mod insert_settings;
mod insert_transfer;
mod multi_mono;
mod plugin_aux;
mod session_presets;

/// Saved display rule for the track meter's gain-reduction readout.
const GR_COMBINED: &str = "meter.combined_gain_reduction";

/// Commands for mixer controls, with live input toggles kept outside document history.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "options.analog_saturation",
            "Activate Analog Saturation",
            ["Options"],
            None,
            "{value?: bool} (omitted: toggle)",
            always,
            toggle_console
        ),
        cmd!(
            "mix.console_coloration",
            "Analog Saturation Settings",
            [],
            None,
            "{enabled?: bool, bypass?: bool, drive?: 0..100, tone?: -100..100, character?: soft|firm} (omitted: read current settings)",
            always,
            console_coloration
        ),
        cmd!(
            "mix.console_placement",
            "Analog Saturation Placement",
            [],
            None,
            "{track?, position?: pre|post} (omitted: read current placement)",
            has_selection,
            console_placement
        ),
        cmd!(
            "mix.console_track_bypass",
            "Analog Saturation Track Bypass",
            [],
            None,
            "{track?, bypass?: bool} (omitted: read current bypass)",
            has_selection,
            console_track_bypass
        ),
        cmd!(
            "mix.convolution_load",
            "Load Impulse Response",
            [],
            None,
            "{track?, slot, path}: load a mono or stereo audio file into a Convolution Reverb insert",
            has_selection,
            convolution::load
        ),
        cmd!(
            "mix.convolution_clear",
            "Clear Impulse Response",
            [],
            None,
            "{track?, slot}: clear the response from a Convolution Reverb insert",
            has_selection,
            convolution::clear
        ),
        cmd!(
            "mix.volume",
            "Set Volume",
            [],
            None,
            "{tracks?, db: -144..12 | delta_db, ignore_groups?: bool} — ignore group links for this move only",
            has_selection,
            volume
        ),
        cmd!(
            "mix.pan",
            "Set Pan",
            [],
            None,
            "{tracks?, pan: -1..1, index?: 0|1 (stereo: required, 0 = left, 1 = right), absolute_group_pan?: bool, gesture?: bool}",
            has_selection,
            pan
        ),
        cmd!(
            "mix.pan_link",
            "Stereo Pan Link",
            [],
            None,
            "{tracks?, mode?: independent|together|opposite} (omitted: read the first track's link)",
            has_selection,
            pan_link
        ),
        cmd!(
            "mix.voice_limit",
            "Playback Voice Limit",
            ["Options"],
            None,
            "{limit: 0..256} (0 leaves every eligible track a voice)",
            always,
            voice_limit
        ),
        cmd!("mix.voice_off", "Voice Off", ["Track"], None, "{tracks?, value?: bool} (omitted: toggle)", has_selection, voice_off),
        cmd!(
            query "mix.voice_status",
            "Playback Voice Status",
            [],
            None,
            "{at?: position, frames?: 1..16384}",
            always,
            voice_status
        ),
        cmd!("mix.mute", "Mute", [], Some("Shift+M"), "{tracks?, value?: bool}", has_selection, |e, p| toggle(
            e,
            p,
            "mix.mute",
            |s, t, v| set_grouped(s, t, "mute", |tr| tr.mixer.mute = v),
            |tr| tr.mixer.mute
        )),
        cmd!("mix.solo", "Solo", [], Some("Shift+S"), "{tracks?, value?: bool, exclusive?: bool}", has_selection, solo),
        cmd!("mix.solo_safe", "Solo Safe", [], None, "{tracks?, value?: bool}", has_selection, |e, p| toggle(
            e,
            p,
            "mix.solo_safe",
            |s, t, v| {
                if let Some(tr) = s.track_mut(t) {
                    tr.mixer.solo_safe = v
                }
            },
            |tr| tr.mixer.solo_safe
        )),
        cmd!("mix.clear_solos", "Clear All Solos", [], None, "{}", always, |e, _| {
            for t in &mut e.session_mut().tracks {
                t.mixer.solo = false
            }
            Ok(json!({}))
        }),
        cmd!("mix.clear_mutes", "Clear All Mutes", [], None, "{}", always, |e, _| {
            for t in &mut e.session_mut().tracks {
                t.mixer.mute = false
            }
            Ok(json!({}))
        }),
        cmd!(noundo "mix.record_arm", "Record Enable", [], Some("Shift+R"), "{tracks?, value?: bool, release_input_on_disarm?: false}", has_selection, record_arm),
        cmd!("mix.record_safe", "Record Safe", [], None, "{tracks?, value?: bool} (omit value to read protection)", has_selection, track_record_safe),
        cmd!(
            "mix.trackpunch_eligible",
            "Prepare TrackPunch Tracks",
            [],
            None,
            "{tracks?, value?: bool} (omitted: read) — mark audio tracks that may join TrackPunch later",
            has_selection,
            trackpunch_eligible
        ),
        cmd!(
            noundo "mix.overlap_to_playlist",
            "Send Overlapped Clips to a Playlist",
            [],
            None,
            "{editing?: bool, recording?: bool} (omitted: read) — keep a completely covered clip on an alternate playlist",
            always,
            overlap_to_playlist
        ),
        cmd!(
            noundo "mix.loop_takes_new_playlists",
            "Create New Playlists when Loop Recording",
            [],
            None,
            "{value?: bool} (omitted: read) — false keeps earlier loop passes muted on the active playlist",
            always,
            loop_takes_new_playlists
        ),
        cmd!(noundo "mix.input_monitor", "Input Monitoring", [], Some("Shift+I"), "{tracks?, value?: bool}", has_selection, |e, p| toggle_runtime(
            e,
            p,
            "mix.input_monitor",
            |s, t, v| {
                if let Some(tr) = s.track_mut(t) {
                    tr.mixer.input_monitor = v
                }
            },
            |tr| tr.mixer.input_monitor
        )),
        cmd!("mix.phase_invert", "Phase Invert", [], None, "{tracks?, value?: bool}", has_selection, |e, p| toggle(
            e,
            p,
            "mix.phase_invert",
            |s, t, v| {
                if let Some(tr) = s.track_mut(t) {
                    tr.mixer.phase_invert = v
                }
            },
            |tr| tr.mixer.phase_invert
        )),
        cmd!("mix.trim", "Input Trim", [], None, "{tracks?, db}", has_selection, |e, p| {
            let tracks = tracks_required(e, "mix.trim", p)?;
            let db = (p.get("db").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad("mix.trim", "`db` (number) required"))? as f32)
                .clamp(-144.0, 24.0);
            let s = e.session_mut();
            for t in tracks {
                if let Some(tr) = s.track_mut(t) {
                    tr.mixer.trim_db = db
                }
            }
            Ok(json!({"db": db}))
        }),
        cmd!(
            "mix.automation_mode",
            "Automation Mode",
            [],
            None,
            "{tracks?, mode: off|read|touch|latch|touch/latch|write|trim, coalesce_trim_on_exit?: bool}",
            has_selection,
            automation_mode
        ),
        cmd!(
            "automation.vca_compensate",
            "Compensate VCA While Writing",
            [],
            None,
            "{tracks?, value?: bool} — omit value to query",
            has_selection,
            vca_compensate
        ),
        cmd!(
            "automation.write_vca_member_level",
            "Write VCA Member Level",
            [],
            None,
            "{track?, at, from?, db} — writes a member volume curve that compensates its VCA",
            has_selection,
            write_vca_member_level
        ),
        cmd!(
            "automation.lane_state",
            "Set Automation Lane State",
            [],
            None,
            "{tracks?, param, read?: bool, write?: bool} — omit read and write to query",
            has_selection,
            automation_lane_state
        ),
        cmd!(
            "automation.track_safe",
            "Automation Safe",
            [],
            None,
            "{tracks?, value?: bool} (omit value to read the per-track protection states)",
            has_selection,
            track_automation_safe
        ),
        cmd!(
            noundo "automation.suspend", "Suspend Automation", [], None, "{value?: bool} (omitted: read current state)", always, suspend
        ),
        cmd!(
            noundo "automation.write_enable",
            "Set Automation Write Enable",
            [],
            None,
            "{type: volume|pan|mute|send_level|send_pan|send_mute|plugin, value?: bool} (omitted: read current state)",
            always,
            write_enable
        ),
        cmd!(
            "mix.insert",
            "Insert Plugin",
            [],
            None,
            "{track?, slot?: 0..9 | a..j, plugin: id, params?: {id: value}, preset?: string, auto_arm?: bool}",
            has_selection,
            insert
        ),
        cmd!(query "mix.session_presets", "List Session Plugin Presets", [], None, "{plugin: id}", always, session_presets::list),
        cmd!(
            noundo "mix.insert_settings_copy", "Copy Plug-in Settings", [], None, "{track?, slot}",
            has_selection, insert_settings::copy
        ),
        cmd!("mix.insert_settings_paste", "Paste Plug-in Settings", [], None, "{track?, slot}", has_selection, insert_settings::paste),
        cmd!("mix.session_preset_save", "Save Plugin Preset in Session", [], None, "{track?, slot, name}", has_selection, session_presets::save),
        cmd!("mix.session_preset_load", "Recall Session Plugin Preset", [], None, "{track?, slot, name}", has_selection, session_presets::load),
        cmd!(
            "mix.ignore_reported_delay",
            "Ignore Reported Track Delay",
            [],
            None,
            "{track?, value?: bool} (omitted: toggle)",
            has_selection,
            ignore_reported_delay
        ),
        cmd!(
            "mix.force_monitor_compensation",
            "Force Monitor Delay Compensation",
            [],
            None,
            "{track?, value?: bool} (omitted: toggle)",
            has_selection,
            force_monitor_compensation
        ),
        cmd!(
            "mix.manual_delay",
            "Set Manual Track Delay",
            [],
            None,
            "{track?, samples?: signed integer, bypass?: bool}",
            has_selection,
            manual_delay
        ),
        cmd!("mix.insert_remove", "Remove Insert", [], None, "{track?, slot}", has_selection, insert_remove),
        cmd!(
            "mix.insert_key",
            "Set Compressor Key Input",
            [],
            None,
            "{track?, slot, bus?: bus id | null (internal); omit bus to read}",
            has_selection,
            insert_key
        ),
        cmd!("mix.insert_active", "Set Insert Active", [], None, "{track?, slot, value?: bool}", has_selection, insert_active),
        cmd!("mix.multi_mono", "Set Multi-Mono Insert", [], None, "{track?, slot, value?: bool}", has_selection, multi_mono::set_mode),
        cmd!(
            "mix.multi_mono_link",
            "Link Mono Channels",
            [],
            None,
            "{track?, slot, channels?: [one-based channels]}; empty clears the group",
            has_selection,
            multi_mono::set_links
        ),
        cmd!(
            "mix.multi_mono_parameter",
            "Set Mono Channel Parameter",
            [],
            None,
            "{track?, slot, channel: one-based, param, value?: number|null}",
            has_selection,
            multi_mono::set_parameter
        ),
        cmd!(
            "mix.plugin_aux_output",
            "Route Plugin Auxiliary Output",
            [],
            None,
            "{track?, slot: insert index or instrument, port: plug-in output ID or Drum Synth MIDI note, bus?: bus ID or null}; omit bus to read",
            has_selection,
            plugin_aux::assign
        ),
        cmd!(
            "mix.hardware_insert",
            "Assign Hardware Insert",
            [],
            None,
            "{track?, slot, send: one-based first output, return: one-based first input, latency: samples}",
            has_selection,
            hardware_insert
        ),
        cmd!("mix.insert_bypass", "Bypass Insert", [], None, "{track?, slot, value?: bool}", has_selection, insert_bypass),
        cmd!(
            noundo "mix.gr_meter_rule",
            "Gain Reduction Meter Rule",
            [],
            None,
            "{rule?: compressor|combined} (omitted: read the saved rule)",
            always,
            gr_meter_rule
        ),
        cmd!(
            noundo "mix.meter_source",
            "Meter Source",
            [],
            None,
            "{path?: bus name|null} (omitted: read the current meter source)",
            always,
            meter_source
        ),
        cmd!(
            noundo "mix.monitor_level",
            "Monitor Levels",
            [],
            None,
            "{tracks?, playback_db?, record_db?, linked?: bool} (omitted: read the saved levels)",
            has_selection,
            monitor_level
        ),
        cmd!(
            "automation.plugin_arm",
            "Arm Plugin Parameter",
            [],
            None,
            "{track?, slot, param, value?: bool} (omitted: read current state)",
            has_selection,
            plugin_arm
        ),
        cmd!(
            "automation.plugin_protect",
            "Protect Plugin Automation",
            [],
            None,
            "{track?, slot, value?: bool} (omitted: read current state)",
            has_selection,
            plugin_protect
        ),
        cmd!(
            "mix.insert_param",
            "Set Plugin Parameter",
            [],
            None,
            "{track?, slot, param, value, gesture?: bool, from?} (gesture records if armed and writing)",
            has_selection,
            insert_param
        ),
        cmd!(
            "mix.insert_params",
            "Set Plugin Parameters",
            [],
            None,
            "{track?, slot, params: {id: value}, preset?: name} (unknown ids and non-numeric values are errors)",
            has_selection,
            insert_params
        ),
        cmd!(
            "mix.insert_move",
            "Move Insert",
            [],
            None,
            "{track?, from, to, to_track?} (cross-track destination must be empty)",
            has_selection,
            |e, p| insert_transfer::run(e, p, false)
        ),
        cmd!("mix.insert_copy", "Copy Insert", [], None, "{track?, from, to, to_track?} (destination must be empty)", has_selection, |e, p| {
            insert_transfer::run(e, p, true)
        }),
        cmd!(
            "mix.send",
            "Assign Send",
            [],
            None,
            "{track?, slot?: 0..9|a..j, bus: name | output: name, level_db?: -144..12, default -144 (silent; kept when re-targeting), pre_fader?: false}",
            has_selection,
            send
        ),
        cmd!(
            "mix.send_to_new_aux",
            "Create Aux Return from Send",
            [],
            None,
            "{track?, slot, name, format?: mono|stereo, level_db?}",
            has_selection,
            send_to_new_aux
        ),
        cmd!("mix.send_to_aux", "Send to Existing Aux Return", [], None, "{track?, slot, aux: track id|name, level_db?}", has_selection, send_to_aux),
        cmd!("mix.send_move", "Move Send", [], None, "{track?, slot, to_track?, to_slot} (empty destination)", has_selection, |e, p| transfer_send(
            e, p, false
        )),
        cmd!("mix.send_copy", "Copy Send", [], None, "{track?, slot, to_track?, to_slot} (empty destination)", has_selection, |e, p| transfer_send(
            e, p, true
        )),
        cmd!(
            "mix.send_active",
            "Activate or Deactivate Send",
            [],
            None,
            "{track?, slot, active?: bool} (omitted: read current state)",
            has_selection,
            send_active
        ),
        cmd!("mix.send_remove", "Remove Send", [], None, "{track?, slot}", has_selection, |e, p| {
            let (t, slot) = track_slot(e, p, "mix.send_remove", SEND_SLOTS)?;
            let session = e.session_mut();
            if let Some(tr) = session.track_mut(t)
                && let Some(s) = tr.mixer.sends.get_mut(slot)
            {
                *s = None
            }
            session.edit.set_flag(&soundcraft_model::inactive_send_flag(t, slot), false);
            session.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(t, slot), false);
            Ok(json!({}))
        }),
        cmd!(
            "mix.send_level",
            "Send Level",
            [],
            None,
            "{track?, slot, db?, pan?, mute?, pre_fader?, follow_main_pan?: bool for stereo sends}",
            has_selection,
            send_level
        ),
        cmd!(
            "mix.copy_current_to_sends",
            "Copy Current Mix to Sends",
            [],
            None,
            "{tracks?, sends: [slot], parameters?: [volume|pan|mute] (default volume and mute), at?}",
            has_selection,
            copy_current_to_sends
        ),
        cmd!(query "mix.bus_users", "Find Bus Users", [], None, "{bus: id or name}", always, bus_users),
        cmd!("mix.new_bus", "New Bus", [], None, "{name, format?: stereo}", always, |e, p| {
            let name = str_param(p, "name").filter(|n| !n.trim().is_empty()).ok_or_else(|| bad("mix.new_bus", "`name` required"))?.to_string();
            let fmt = str_param(p, "format").and_then(soundcraft_model::ChannelFormat::from_id).unwrap_or(soundcraft_model::ChannelFormat::Stereo);
            let id = e.session_mut().add_bus(&name, fmt);
            Ok(json!({"bus": id}))
        }),
        cmd!(
            "automation.set_point",
            "Add Automation Breakpoint",
            [],
            None,
            "{track?, param: volume|pan|mute|send_a_level|plugin:a:<id>, at, value, from?}",
            has_selection,
            set_point
        ),
        cmd!(
            "automation.insert_previous_value",
            "Add Breakpoint at Previous Value",
            ["Edit", "Automation"],
            None,
            "{tracks?, param?, at?} — uses the shown lane and edit insertion by default",
            has_selection,
            |e, p| insert_adjacent_point(e, p, "automation.insert_previous_value", false)
        ),
        cmd!(
            "automation.insert_next_value",
            "Add Breakpoint at Next Value",
            ["Edit", "Automation"],
            None,
            "{tracks?, param?, at?} — uses the shown lane and edit insertion by default",
            has_selection,
            |e, p| insert_adjacent_point(e, p, "automation.insert_next_value", true)
        ),
        cmd!(
            query "automation.volume_composite", "Read Volume Composite", [], None,
            "{tracks?, at?} — reads base, trim, and resulting fader gain", has_selection, volume_composite
        ),
        cmd!(
            "automation.write_volume_trim_point",
            "Write Fader Trim Point",
            [],
            None,
            "{tracks?, slot?, at, from?, db, restore_db?} — writes a relative main or send fader offset and preserves the surrounding curve",
            has_selection,
            write_volume_trim_point
        ),
        cmd!(
            "automation.write_mute_run",
            "Write Mute Interval",
            [],
            None,
            "{tracks?, start, end, muted: bool} — writes a half-open [start, end) interval",
            has_selection,
            write_mute_run
        ),
        cmd!("automation.write_range", "Write Automation", [], None, "{track?, param, start?, end?, value}", has_selection, write_range),
        cmd!("automation.clear", "Clear Automation", [], None, "{track?, param?, start?, end?}", has_selection, clear_lane),
        cmd!(
            "automation.thin",
            "Thin",
            ["Edit", "Automation"],
            Some("Cmd+Alt+T"),
            "{tracks?, param?, start?, end?, tolerance?: 0.1} (inclusive bounds)",
            has_selection,
            |e, p| thin(e, p, false)
        ),
        cmd!("automation.thin_all", "Thin All", ["Edit", "Automation"], None, "{tolerance?: 0.1}", has_tracks, |e, p| thin(e, p, true)),
        cmd!(
            noundo "automation.capture_current", "Capture Current Automation", [], None,
            "{tracks?, parameters?: [automation param], at?, append?: false} — captures the shown lanes when parameters are omitted",
            has_selection, capture_automation
        ),
        cmd!(
            "automation.punch_capture",
            "Write Captured Automation",
            [],
            None,
            "{start?, end?} — writes the captured controls over the half-open range",
            has_automation_capture,
            punch_automation_capture
        ),
        cmd!(
            "automation.punch_capture_to_next",
            "Write Captured Automation to Next Breakpoints",
            [],
            None,
            "{start?} — writes each captured control up to its own next point. Defaults to the playhead or edit insertion.",
            has_automation_capture,
            punch_automation_capture_to_next
        ),
        cmd!(
            "automation.commit_volume_preview",
            "Commit Volume Preview",
            [],
            None,
            "{values: [{track, db}], start, end} — writes proposed values over the half-open range",
            has_tracks,
            commit_volume_preview
        ),
        cmd!("automation.write_to_current", "Write to Current", ["Edit", "Automation"], Some("Cmd+/"), "{tracks?}", has_range, |e, p| write_current(
            e, p, false
        )),
        cmd!("automation.write_to_all", "Write to All Enabled", ["Edit", "Automation"], Some("Cmd+Alt+/"), "{tracks?}", has_range, |e, p| {
            write_current(e, p, true)
        }),
        cmd!(
            "automation.volume_to_clip_gain",
            "Convert Volume Automation to Clip Gain",
            ["Edit", "Automation"],
            None,
            "{tracks?}",
            has_range,
            vol_to_clip_gain
        ),
        cmd!(
            "automation.clip_gain_to_volume",
            "Convert Clip Gain to Volume Automation",
            ["Edit", "Automation"],
            None,
            "{tracks?}",
            has_range,
            clip_gain_to_vol
        ),
        cmd!(
            "automation.copy_to_send",
            "Copy to Send...",
            ["Edit", "Automation"],
            Some("Cmd+Alt+H"),
            "{tracks?, send?: slot | sends?: [slot], parameters?: [volume|pan|mute]} (explicit parameters replace matching lanes)",
            has_selection,
            copy_to_send
        ),
    ]
}

/// `t` plus eligible same-type tracks in the built-in group and members of named groups that link `attr`.
fn grouped_ids(s: &Session, t: TrackId, attr: &str) -> Vec<TrackId> {
    let mut ids = vec![t];
    if s.edit.flag(soundcraft_model::GROUPS_SUSPENDED) {
        return ids;
    }
    ids.extend(same_type_mix_members(s, t));
    for g in &s.groups {
        if links_mix_control(&s.edit, g, t, attr) {
            for m in &g.members {
                if !ids.contains(m) {
                    ids.push(*m);
                }
            }
        }
    }
    ids
}

fn same_type_mix_members(s: &Session, t: TrackId) -> impl Iterator<Item = TrackId> + '_ {
    let kind = s
        .track(t)
        .filter(|track| s.edit.flag(soundcraft_model::ALL_MIX_GROUP_ACTIVE) && !track.inactive && track.kind != soundcraft_model::TrackKind::Video)
        .map(|track| track.kind);
    kind.into_iter()
        .flat_map(move |kind| s.tracks.iter().filter(move |track| track.id != t && !track.inactive && track.kind == kind).map(|track| track.id))
}

fn links_mix_control(edit: &soundcraft_model::EditState, group: &soundcraft_model::Group, track: TrackId, attribute: &str) -> bool {
    group.active && group.mix && group.members.contains(&track) && crate::group_links::mix_linked(edit, group, attribute)
}

/// Apply a change to `t` and its active mix-group siblings.
fn record_arm(e: &mut Engine, p: &Value) -> Result<Value> {
    let release = bool_or(p, "release_input_on_disarm", false) && !e.transport.playing && !e.transport.recording;
    let tracks = tracks_required(e, "mix.record_arm", p)?;
    let s = e.runtime_session_mut();
    let armable = |id| s.track(id).is_some_and(|track| track.kind.has_playlist() && !crate::record_safe(&s.edit, id));
    let sources: Vec<_> = tracks.into_iter().filter(|&id| armable(id)).collect();
    let armed =
        p.get("value").and_then(Value::as_bool).unwrap_or_else(|| sources.iter().any(|&id| s.track(id).is_some_and(|track| !track.mixer.record_arm)));
    let members: std::collections::BTreeSet<_> = sources.into_iter().flat_map(|id| grouped_ids(s, id, "record")).filter(|&id| armable(id)).collect();
    let dpe_min = s.edit.value("options.dpe_min_length_samples", 0.0).max(0.0) as i64;
    if armed && dpe_min > 0 && s.edit.flag("options.destructive_punch") {
        let seconds = |samples: i64| samples as f64 / s.sample_rate.hz() as f64;
        let short: Vec<String> = members
            .iter()
            .filter_map(|id| {
                let track = s.track(*id)?;
                let longest = track.playlist().map_or(0, |playlist| playlist.clips.iter().map(|clip| clip.length).max().unwrap_or(0));
                (longest < dpe_min).then(|| format!("{} ({:.1} s of {:.1} s)", track.name, seconds(longest), seconds(dpe_min)))
            })
            .collect();
        if !short.is_empty() {
            return Err(bad(
                "mix.record_arm",
                format!("prepare DestructivePunch media to the configured length before arming: {}", short.join(", ")),
            ));
        }
    }
    let exclusive = armed && s.edit.flag("options.record_arm_exclusive");
    for id in &members {
        if let Some(track) = s.track_mut(*id) {
            if release && track.mixer.record_arm && !armed {
                track.mixer.input_monitor = false;
            }
            track.mixer.record_arm = armed;
        }
    }
    if exclusive {
        for track in &mut s.tracks {
            if track.kind == TrackKind::Audio && !members.contains(&track.id) {
                track.mixer.record_arm = false;
                if release {
                    track.mixer.input_monitor = false;
                }
            }
        }
    }
    Ok(json!({"value": armed}))
}

fn trackpunch_eligible(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.trackpunch_eligible";
    let tracks = tracks_required(e, CMD, p)?;
    let desired = match p.get("value") {
        None => None,
        Some(value) => Some(value.as_bool().ok_or_else(|| bad(CMD, "`value` must be a boolean"))?),
    };
    let mut report = Vec::new();
    for id in tracks {
        let Some(track) = e.session().track(id).filter(|track| track.kind == TrackKind::Audio) else { continue };
        let armed = track.mixer.record_arm;
        let flag = format!("mix.trackpunch_eligible.{}", id.0);
        if let Some(value) = desired {
            e.session_mut().edit.set_flag(&flag, value);
        }
        let eligible = e.session().edit.flag(&flag);
        report.push(json!({"track": id, "eligible": eligible, "armed": armed}));
    }
    Ok(json!({"tracks": report}))
}

fn overlap_to_playlist(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.overlap_to_playlist";
    let optional = |key: &str| -> Result<Option<bool>> {
        match p.get(key) {
            None => Ok(None),
            Some(value) => value.as_bool().map(Some).ok_or_else(|| bad(CMD, format!("`{key}` must be a boolean"))),
        }
    };
    let editing = optional("editing")?;
    let recording = optional("recording")?;
    let edit = &mut e.session_mut().edit;
    if let Some(value) = editing {
        edit.set_flag(crate::edit::PRESERVE_OVERLAP_EDIT, value);
    }
    if let Some(value) = recording {
        edit.set_flag(crate::edit::PRESERVE_OVERLAP_RECORD, value);
    }
    Ok(json!({
        "editing": edit.flag(crate::edit::PRESERVE_OVERLAP_EDIT),
        "recording": edit.flag(crate::edit::PRESERVE_OVERLAP_RECORD),
    }))
}

fn loop_takes_new_playlists(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.loop_takes_new_playlists";
    let before = !e.session().edit.flag("options.loop_takes_single_playlist");
    let value = match p.get("value") {
        None => before,
        Some(value) => value.as_bool().ok_or_else(|| bad(CMD, "`value` must be a boolean"))?,
    };
    e.session_mut().edit.set_flag("options.loop_takes_single_playlist", !value);
    Ok(json!({"value": value}))
}

fn track_record_safe(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.record_safe";
    let tracks = tracks_required(e, CMD, p)?;
    let desired = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad(CMD, "`value` must be a boolean"))).transpose()?;
    let mut states = Vec::new();
    for id in tracks {
        if !e.session().track(id).is_some_and(|track| track.kind.has_playlist()) {
            continue;
        }
        let current = crate::record_safe(&e.session().edit, id);
        let safe = desired.unwrap_or(current);
        if current != safe {
            let s = e.session_mut();
            s.edit.set_flag(&crate::record_safe_flag(id), safe);
            if safe && let Some(track) = s.track_mut(id) {
                track.mixer.record_arm = false;
            }
        }
        states.push(json!({"track": id, "safe": safe}));
    }
    Ok(json!({"tracks": states}))
}

fn set_grouped(s: &mut Session, t: TrackId, attr: &str, f: impl Fn(&mut soundcraft_model::Track)) {
    for id in grouped_ids(s, t, attr) {
        if let Some(tr) = s.track_mut(id) {
            f(tr);
        }
    }
}

fn toggle(e: &mut Engine, p: &Value, cmd: &str, set: fn(&mut Session, TrackId, bool), get: fn(&soundcraft_model::Track) -> bool) -> Result<Value> {
    let tracks = tracks_required(e, cmd, p)?;
    let s = e.session_mut();
    let v = p.get("value").and_then(Value::as_bool).unwrap_or_else(|| !tracks.iter().all(|t| s.track(*t).is_some_and(get)));
    for t in &tracks {
        set(s, *t, v);
    }
    Ok(json!({"value": v}))
}

/// Toggle live input flags without marking the saved document as changed.
fn toggle_runtime(
    e: &mut Engine,
    p: &Value,
    cmd: &str,
    set: impl Fn(&mut Session, TrackId, bool),
    get: fn(&soundcraft_model::Track) -> bool,
) -> Result<Value> {
    let tracks = tracks_required(e, cmd, p)?;
    let s = e.runtime_session_mut();
    let v = p.get("value").and_then(Value::as_bool).unwrap_or_else(|| !tracks.iter().all(|t| s.track(*t).is_some_and(get)));
    for t in &tracks {
        set(s, *t, v);
    }
    Ok(json!({"value": v}))
}

fn volume(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "mix.volume", p)?;
    let abs = p.get("db").and_then(Value::as_f64);
    let delta = p.get("delta_db").and_then(Value::as_f64);
    if abs.is_none() && delta.is_none() {
        return Err(bad("mix.volume", "`db` or `delta_db` required"));
    }
    let ignore_groups = match p.get("ignore_groups") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad("mix.volume", "`ignore_groups` must be a boolean"))?,
    };
    let s = e.session_mut();
    // The fader stops at -144 and +12 dB. The reply says when a value was held there: +15 dB used
    // to play at +12 with nothing to show it.
    let clamped = std::cell::Cell::new(false);
    let fader = |db: f32| {
        if !VOLUME_FADER_RANGE.contains(&db) {
            clamped.set(true);
        }
        bounded_volume(db)
    };
    let mut assignments = volume_assignments(s, &tracks, ignore_groups);
    for t in &tracks {
        let Some(linked) = assignments.remove(t) else { continue };
        let cur = s.track(*t).map_or(0.0, |tr| tr.mixer.volume_db);
        let new = match (abs, delta) {
            (Some(a), _) => a as f32,
            (None, Some(d)) => cur + d as f32,
            _ => cur,
        };
        let new = if new.is_finite() { fader(new) } else { cur };
        if new != cur {
            move_linked_volume(s, *t, new, new - cur, &linked, &fader);
        }
    }
    // Every requested track at its final volume, also one that moved as a group sibling of an
    // earlier target and was skipped above.
    let volumes: Vec<Value> = tracks.iter().filter_map(|t| s.track(*t)).map(|tr| json!({"track": tr.id.0, "db": tr.mixer.volume_db})).collect();
    Ok(json!({"tracks": tracks.len(), "volumes": volumes, "clamped": clamped.get()}))
}

fn volume_assignments(s: &Session, explicit: &[TrackId], ignore_groups: bool) -> std::collections::BTreeMap<TrackId, Vec<TrackId>> {
    let mut owners = std::collections::BTreeMap::new();
    if !ignore_groups && !s.edit.flag(soundcraft_model::GROUPS_SUSPENDED) {
        // A group claims its members only when one of the requested faders can lead it.
        // A member claimed by an earlier group cannot be moved again by a lower group.
        for group in &s.groups {
            let driver = explicit
                .iter()
                .copied()
                .find(|track| links_mix_control(&s.edit, group, *track, "volume") && owners.get(track).is_none_or(|owner| owner == track));
            if let Some(driver) = driver {
                for &member in &group.members {
                    owners.entry(member).or_insert(driver);
                }
            }
        }
        // The built-in link is a fallback after the explicitly ordered groups.
        for &track in explicit {
            if owners.get(&track).is_none_or(|owner| *owner == track) {
                owners.entry(track).or_insert(track);
                for id in same_type_mix_members(s, track) {
                    owners.entry(id).or_insert(track);
                }
            }
        }
    }
    for &track in explicit {
        owners.entry(track).or_insert(track);
    }
    let mut assignments = std::collections::BTreeMap::<TrackId, Vec<TrackId>>::new();
    for (track, owner) in owners {
        assignments.entry(owner).or_default().push(track);
    }
    assignments
}

const VOLUME_FADER_RANGE: std::ops::RangeInclusive<f32> = -144.0..=12.0;

fn bounded_volume(db: f32) -> f32 {
    db.clamp(*VOLUME_FADER_RANGE.start(), *VOLUME_FADER_RANGE.end())
}

fn move_linked_volume(s: &mut Session, driver: TrackId, new: f32, delta: f32, members: &[TrackId], fader: &impl Fn(f32) -> f32) {
    for &id in members {
        let Some(visible) = s.track(id).map(|track| track.mixer.volume_db) else { continue };
        let key = format!("mix.volume.unclamped.{}", id.0);
        // Only the knob stops. Retain a linked follower's unconstrained level in the same
        // undoable edit so moving back from a stop can restore the original offset.
        let ideal = if id == driver {
            new
        } else {
            let previous = s.edit.values.get(&key).copied().map(|db| db as f32);
            previous.filter(|db| db.is_finite() && bounded_volume(*db) == visible).unwrap_or(visible) + delta
        };
        let level = fader(ideal);
        if ideal == level {
            s.edit.values.remove(&key);
        } else {
            s.edit.values.insert(key, f64::from(ideal));
        }
        if let Some(track) = s.track_mut(id) {
            track.mixer.volume_db = level;
        }
    }
}

fn pan(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "mix.pan", p)?;
    let v = (p.get("pan").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad("mix.pan", "`pan` (number) required"))? as f32)
        .clamp(-1.0, 1.0);
    // A stereo track has one panner per channel, so it must say which: moving only the left one
    // by default folded the left channel into the right. An index the track lacks is an error too.
    // `null` means no index, as with `slot`. `i64_or` rounds, so the number has to be whole already.
    let idx = match p.get("index") {
        None | Some(Value::Null) => None,
        Some(i) => {
            let whole = i.as_f64().is_some_and(|f| f.fract() == 0.0);
            Some(usize::try_from(i64_or(p, "index", -1)).ok().filter(|n| whole && *n <= 1).ok_or_else(|| bad("mix.pan", "`index` must be 0 or 1"))?)
        }
    };
    let absolute = match p.get("absolute_group_pan") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad("mix.pan", "`absolute_group_pan` must be a boolean"))?,
    };
    let s = e.session();
    for tr in tracks.iter().filter_map(|t| s.track(*t)) {
        match (idx, tr.mixer.pan.len()) {
            (None, 2) => return Err(bad("mix.pan", format!("`{}` is stereo: give `index` 0 (left channel) or 1 (right channel)", tr.name))),
            (Some(1), 1) => return Err(bad("mix.pan", format!("`{}` is mono: its only panner is `index` 0", tr.name))),
            _ => {}
        }
    }
    let idx = idx.unwrap_or(0);
    let targets = group_pan_values(s, &tracks, idx, v, absolute);
    let writes = (bool_or(p, "gesture", false)
        && e.transport.playing
        && !s.edit.flag(AUTOMATION_SUSPENDED)
        && !s.edit.flag(AutomationWriteType::Pan.disarmed_flag()))
    .then_some(e.transport.position.max(0));
    let param = AutoParam::Pan(idx as u8);
    let mut written_tracks = Vec::new();
    if !targets.is_empty() {
        let s = e.session_mut();
        for (id, value) in targets {
            let writing = soundcraft_model::automation_lane_enabled(&s.edit, soundcraft_model::AutomationLaneAccess::Write, id, &param)
                && !soundcraft_model::automation_write_safe(&s.edit, id);
            let link = soundcraft_model::stereo_pan_link(&s.edit, id);
            if let Some(track) = s.track_mut(id)
                && let Some(slot) = track.mixer.pan.get_mut(idx)
            {
                *slot = value;
                let other = 1 - idx;
                match link {
                    soundcraft_model::StereoPanLink::Independent => {}
                    soundcraft_model::StereoPanLink::Together => {
                        if let Some(slot) = track.mixer.pan.get_mut(other) {
                            *slot = value;
                        }
                    }
                    soundcraft_model::StereoPanLink::Opposite => {
                        if let Some(slot) = track.mixer.pan.get_mut(other) {
                            *slot = -value;
                        }
                    }
                }
                if let Some(at) = writes.filter(|_| {
                    writing
                        && !track.inactive
                        && matches!(
                            track.mixer.automation_mode,
                            AutomationMode::Write | AutomationMode::Touch | AutomationMode::Latch | AutomationMode::TouchLatch
                        )
                }) {
                    track.lane_mut(&param).set_point(at, value);
                    written_tracks.push(id);
                }
            }
        }
    }
    if written_tracks.is_empty() {
        return Ok(json!({"pan": v}));
    }
    written_tracks.sort_unstable();
    Ok(json!({"pan": v, "automation_at": writes, "written_tracks": written_tracks}))
}

fn pan_link(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "mix.pan_link";
    let tracks = tracks_required(e, ID, p)?;
    let Some(mode) = p.get("mode") else {
        let Some(track) = tracks.first().and_then(|id| e.session().track(*id)) else {
            return Err(bad(ID, "select a track"));
        };
        return Ok(json!({"track": track.id, "mode": soundcraft_model::stereo_pan_link(&e.session().edit, track.id).id()}));
    };
    let mode = mode.as_str().and_then(soundcraft_model::StereoPanLink::from_id).ok_or_else(|| bad(ID, "choose independent, together or opposite"))?;
    let stereo: Vec<_> =
        tracks.iter().filter_map(|id| e.session().track(*id)).filter(|track| track.mixer.pan.len() == 2).map(|track| track.id).collect();
    if stereo.is_empty() {
        return Err(bad(ID, "select a stereo track"));
    }
    for id in &stereo {
        soundcraft_model::set_stereo_pan_link(&mut e.session_mut().edit, *id, mode);
    }
    Ok(json!({"tracks": stereo, "mode": mode.id()}))
}

fn group_pan_values(s: &Session, tracks: &[TrackId], index: usize, pan: f32, absolute: bool) -> std::collections::HashMap<TrackId, f32> {
    let direct = tracks.iter().filter_map(|id| {
        let track = s.track(*id)?;
        Some((track, *track.mixer.pan.get(index)?))
    });
    // Explicit targets always receive the commanded value. Linked members follow the first
    // compatible target in the command and each member is updated only once.
    let mut values: std::collections::HashMap<_, _> = direct.clone().map(|(track, _)| (track.id, pan)).collect();
    for (track, current) in direct {
        let delta = pan - current;
        for member in grouped_ids(s, track.id, soundcraft_model::MIX_GROUP_PAN_ATTRIBUTE).into_iter().filter_map(|id| s.track(id)) {
            if member.format == track.format
                && let Some(member_pan) = member.mixer.pan.get(index)
            {
                values.entry(member.id).or_insert_with(|| if absolute { pan } else { (member_pan + delta).clamp(-1.0, 1.0) });
            }
        }
    }
    values
}

fn voice_limit(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.voice_limit";
    let limit = p.get("limit").and_then(Value::as_u64).filter(|limit| *limit <= 256).ok_or_else(|| bad(CMD, "give a whole `limit` from 0 to 256"))?;
    let s = e.session_mut();
    if limit == 0 {
        s.edit.values.remove(soundcraft_mix::VOICE_LIMIT);
    } else {
        s.edit.values.insert(soundcraft_mix::VOICE_LIMIT.into(), limit as f64);
    }
    Ok(json!({"limit":limit}))
}

fn voice_off(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.voice_off";
    let tracks = tracks_required(e, CMD, p)?;
    let s = e.session_mut();
    let requested = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad(CMD, "`value` must be a boolean"))).transpose()?;
    let mut changed = Vec::new();
    let mut value = false;
    for track in tracks {
        let key = soundcraft_mix::voice_off_flag(track);
        let next = requested.unwrap_or(!s.edit.flag(&key));
        value = next;
        if s.edit.flag(&key) != next {
            s.edit.set_flag(&key, next);
            changed.push(track);
        }
    }
    Ok(json!({"tracks":changed, "value":value}))
}

fn voice_status(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.voice_status";
    let at = match p.get("at") {
        None => e.transport.position.max(0),
        Some(_) => position_param(e, CMD, p, "at")?.unwrap_or(0),
    };
    let frames = p.get("frames").and_then(Value::as_u64).map_or(512, |frames| frames.clamp(1, 16_384) as usize);
    let s = e.session();
    let (assigned, waiting, off) = soundcraft_mix::voice_slots(s, at, frames);
    let entries: Vec<_> = s
        .tracks
        .iter()
        .filter(|track| track.kind != TrackKind::Master && track.kind != TrackKind::Vca)
        .map(|track| {
            let off = off.contains(&track.id);
            let armed = track.mixer.record_arm;
            json!({
                "track":track.id,
                "name":track.name,
                "assigned":assigned.contains(&track.id),
                "waiting":waiting.contains(&track.id),
                "voice_off":off,
                "record_armed":armed,
                "record_eligible":armed && !off,
            })
        })
        .collect();
    let limit = s.edit.values.get(soundcraft_mix::VOICE_LIMIT).copied().unwrap_or(0.0);
    Ok(json!({"limit":limit,"assigned":assigned,"waiting":waiting,"off":off,"tracks":entries}))
}

fn solo(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "mix.solo", p)?;
    let exclusive = bool_or(p, "exclusive", e.session().edit.solo_mode.contains("xor"));
    let s = e.session_mut();
    let v = p.get("value").and_then(Value::as_bool).unwrap_or_else(|| !tracks.iter().all(|t| s.track(*t).is_some_and(|tr| tr.mixer.solo)));
    if exclusive && v {
        for tr in &mut s.tracks {
            tr.mixer.solo = false;
        }
    }
    for t in &tracks {
        set_grouped(s, *t, "solo", |tr| tr.mixer.solo = v);
    }
    Ok(json!({"value": v}))
}

fn suspend(e: &mut Engine, p: &Value) -> Result<Value> {
    let current = e.session().edit.flag(AUTOMATION_SUSPENDED);
    let value = match p.get("value") {
        None => current,
        Some(value) => value.as_bool().ok_or_else(|| bad("automation.suspend", "`value` must be a boolean"))?,
    };
    if current != value {
        e.session_mut().edit.set_flag(AUTOMATION_SUSPENDED, value);
    }
    Ok(json!({"value": value}))
}

fn write_enable(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.write_enable";
    let kind = str_param(p, "type")
        .and_then(|kind| AutomationWriteType::ALL.into_iter().find(|t| t.id() == kind))
        .ok_or_else(|| bad(id, "unknown automation type"))?;
    let flag = kind.disarmed_flag();
    let current = !e.session().edit.flag(flag);
    let value = match p.get("value") {
        None => current,
        Some(value) => value.as_bool().ok_or_else(|| bad(id, "`value` must be a boolean"))?,
    };
    if current != value {
        e.session_mut().edit.set_flag(flag, !value);
    }
    Ok(json!({"type": kind.id(), "value": value}))
}

fn vca_compensate(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.vca_compensate";
    let tracks = tracks_required(e, id, p)?;
    let value = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad(id, "`value` must be a boolean"))).transpose()?;
    let session = e.session();
    if tracks.iter().any(|&id| session.track(id).is_none_or(|track| soundcraft_mix::VcaMemberLevel::new(session, track).is_none())) {
        return Err(bad(id, "choose tracks assigned to a VCA controller"));
    }
    let mut states = Vec::with_capacity(tracks.len());
    for track in tracks {
        let flag = soundcraft_model::vca_ride_flag(track);
        let current = e.session().edit.flag(&flag);
        let enabled = value.unwrap_or(current);
        if enabled != current {
            e.session_mut().edit.set_flag(&flag, enabled);
        }
        states.push(json!({"track": track, "value": enabled}));
    }
    Ok(json!({"tracks": states}))
}

fn write_vca_member_level(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.write_vca_member_level";
    let track = track_param(e, id, p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad(id, "select a VCA member"))?;
    let at = position_param(e, id, p, "at")?.ok_or_else(|| bad(id, "`at` required"))?.max(0);
    let from = position_param(e, id, p, "from")?;
    if from.is_some_and(|from| !(0..=at).contains(&from)) {
        return Err(bad(id, "`from` must be between zero and `at`"));
    }
    let target = p.get("db").and_then(Value::as_f64).filter(|db| db.is_finite()).ok_or_else(|| bad(id, "`db` required"))?.clamp(-144.0, 12.0) as f32;
    let session = e.session();
    let member = session.track(track).ok_or_else(|| bad(id, "no track"))?;
    let levels = soundcraft_mix::VcaMemberLevel::new(session, member).ok_or_else(|| bad(id, "choose a VCA member"))?;
    if member.inactive
        || session.edit.flag(AUTOMATION_SUSPENDED)
        || session.edit.flag(AutomationWriteType::Volume.disarmed_flag())
        || soundcraft_model::automation_write_safe(&session.edit, track)
        || !soundcraft_model::automation_lane_enabled(&session.edit, soundcraft_model::AutomationLaneAccess::Write, track, &AutoParam::Volume)
    {
        return Err(bad(id, "volume automation writing is disabled for this member"));
    }

    let mut points = Vec::new();
    if let Some(from) = from.filter(|&from| from < at) {
        // A Write-mode track's playback can bypass the volume lane, but its previous written
        // point still defines the start of the next ramp in the stored document.
        let raw = member.lane(&AutoParam::Volume).map_or(member.mixer.volume_db, |lane| lane.value_at(from, member.mixer.volume_db));
        let previous = raw + levels.offset_at(from);
        let mut cursor = from;
        while let Some(knot) = levels.next_offset_breakpoint(cursor).filter(|&knot| knot < at) {
            let fraction = (knot - from) as f64 / (at - from) as f64;
            let effective = f64::from(previous) + (f64::from(target) - f64::from(previous)) * fraction;
            points.push(soundcraft_model::AutomationPoint { at: knot, value: effective as f32 - levels.offset_at(knot) });
            cursor = knot;
        }
    }
    points.push(soundcraft_model::AutomationPoint { at, value: (target - levels.offset_at(at)).clamp(f32::MIN, f32::MAX) });
    let lane = e.session_mut().track_mut(track).ok_or_else(|| bad(id, "no track"))?.lane_mut(&AutoParam::Volume);
    let first = from.and_then(|from| from.checked_add(1)).unwrap_or(at).min(at);
    let lo = lane.points.partition_point(|point| point.at < first);
    let hi = lane.points.partition_point(|point| point.at <= at);
    lane.points.splice(lo..hi, points);
    Ok(json!({"at": at}))
}

fn automation_lane_state(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::{
        AutomationLaneAccess::{Read, Write},
        automation_lane_enabled, automation_lane_flag,
    };
    let id = "automation.lane_state";
    let tracks = tracks_required(e, id, p)?;
    let param = str_param(p, "param").and_then(AutoParam::parse).ok_or_else(|| bad(id, "specify a known automation lane"))?;
    let setting = |key: &str| p.get(key).map(|value| value.as_bool().ok_or_else(|| bad(id, format!("`{key}` must be a boolean")))).transpose();
    let read = setting("read")?;
    let write = setting("write")?;
    let mut states = Vec::with_capacity(tracks.len());
    for track in tracks {
        for (access, value) in [(Read, read), (Write, write)] {
            if let Some(value) = value
                && value != automation_lane_enabled(&e.session().edit, access, track, &param)
            {
                e.session_mut().edit.set_flag(&automation_lane_flag(access, track, &param), !value);
            }
        }
        let edit = &e.session().edit;
        states.push(json!({
            "track": track,
            "read": automation_lane_enabled(edit, Read, track, &param),
            "write": automation_lane_enabled(edit, Write, track, &param),
        }));
    }
    Ok(json!({"tracks": states}))
}

fn track_automation_safe(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::{automation_write_safe, automation_write_safe_flag};

    let id = "automation.track_safe";
    let tracks = tracks_required(e, id, p)?;
    let desired = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad(id, "`value` must be a boolean"))).transpose()?;
    let mut changed = 0;
    let mut states = Vec::with_capacity(tracks.len());
    for track in tracks {
        let current = automation_write_safe(&e.session().edit, track);
        let safe = desired.unwrap_or(current);
        if current != safe {
            e.session_mut().edit.set_flag(&automation_write_safe_flag(track), safe);
            changed += 1;
        }
        states.push(json!({"track": track, "safe": safe}));
    }
    Ok(json!({"tracks": states, "changed": changed}))
}

fn automation_mode(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.automation_mode";
    let tracks = tracks_required(e, id, p)?;
    let mode = str_param(p, "mode").and_then(AutomationMode::from_id).ok_or_else(|| bad(id, "unknown mode"))?;
    let coalesce = p
        .get("coalesce_trim_on_exit")
        .map(|value| value.as_bool().ok_or_else(|| bad(id, "`coalesce_trim_on_exit` must be a boolean")))
        .transpose()?
        .unwrap_or(false);
    let session = e.session_mut();
    for id in tracks {
        if let Some(track) = session.track_mut(id) {
            if coalesce && track.mixer.automation_mode == AutomationMode::Trim && mode != AutomationMode::Trim {
                super::track_more::merge_fader_trim(track);
            }
            track.mixer.automation_mode = mode;
        }
    }
    Ok(json!({"mode": mode}))
}

fn slot_of(p: &Value, key: &str, max: usize) -> Option<usize> {
    slot_value(p.get(key)?, max)
}

pub(super) fn slot_value(v: &Value, max: usize) -> Option<usize> {
    let i = if let Some(n) = v.as_u64() {
        usize::try_from(n).ok()?
    } else {
        let s = v.as_str()?.trim().to_ascii_lowercase();
        let c = s.chars().next()?;
        if s.len() == 1 && c.is_ascii_lowercase() { (c as u8 - b'a') as usize } else { s.parse().ok()? }
    };
    (i < max).then_some(i)
}

fn slot_error(cmd: &str, max: usize) -> EngineError {
    bad(cmd, format!("`slot` must be 0..{} or a..{}", max - 1, (b'a' + max as u8 - 1) as char))
}

fn track_slot(e: &Engine, p: &Value, cmd: &str, max: usize) -> Result<(TrackId, usize)> {
    let t = tracks_required(e, cmd, p)?.first().copied().ok_or_else(|| bad(cmd, "no track"))?;
    let slot = slot_of(p, "slot", max).ok_or_else(|| slot_error(cmd, max))?;
    Ok((t, slot))
}

/// An optional `slot`: absent (or null) means "first free"; a present but invalid value is
/// an error, never silently treated as absent.
fn optional_slot(p: &Value, cmd: &str, max: usize) -> Result<Option<usize>> {
    match p.get("slot") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => slot_of(p, "slot", max).map(Some).ok_or_else(|| slot_error(cmd, max)),
    }
}

fn toggle_console(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::console::ConsoleColoration;

    let mut settings = ConsoleColoration::of(&e.session().edit);
    let enabled = match p.get("value") {
        Some(value) => value.as_bool().ok_or_else(|| bad("options.analog_saturation", "`value` must be a boolean"))?,
        None => !settings.enabled,
    };
    if settings.enabled != enabled {
        settings.enabled = enabled;
        settings.store(&mut e.session_mut().edit);
    }
    Ok(json!({"value": enabled}))
}

fn console_coloration(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::console::{ConsoleCharacter, ConsoleColoration};

    let command = "mix.console_coloration";
    let current = ConsoleColoration::of(&e.session().edit);
    let mut settings = current;
    if let Some(enabled) = p.get("enabled") {
        settings.enabled = enabled.as_bool().ok_or_else(|| bad(command, "`enabled` must be a boolean"))?;
    }
    if let Some(bypass) = p.get("bypass") {
        settings.bypass = bypass.as_bool().ok_or_else(|| bad(command, "`bypass` must be a boolean"))?;
    }
    if let Some(drive) = p.get("drive") {
        settings.drive =
            drive.as_f64().filter(|drive| (0.0..=100.0).contains(drive)).ok_or_else(|| bad(command, "`drive` must be between 0 and 100"))? as f32;
    }
    if let Some(tone) = p.get("tone") {
        settings.tone =
            tone.as_f64().filter(|tone| (-100.0..=100.0).contains(tone)).ok_or_else(|| bad(command, "`tone` must be between -100 and 100"))? as f32;
    }
    if let Some(character) = p.get("character") {
        settings.character = character.as_str().and_then(ConsoleCharacter::parse).ok_or_else(|| bad(command, "`character` must be soft or firm"))?;
    }
    if settings != current {
        settings.store(&mut e.session_mut().edit);
    }
    Ok(
        json!({"enabled": settings.enabled, "bypass": settings.bypass, "drive": settings.drive, "tone": settings.tone, "character": settings.character.id()}),
    )
}

fn console_placement(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::console::ConsolePlacement;

    let command = "mix.console_placement";
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if e.session().track(track).is_none_or(|track| track.kind != soundcraft_model::TrackKind::Audio) {
        return Err(bad(command, "select an audio track"));
    }
    let current = ConsolePlacement::of(&e.session().edit, track);
    let placement = match p.get("position") {
        Some(position) => position.as_str().and_then(ConsolePlacement::parse).ok_or_else(|| bad(command, "`position` must be pre or post"))?,
        None => current,
    };
    if placement != current {
        placement.store(&mut e.session_mut().edit, track);
    }
    Ok(json!({"track": track, "position": placement.id()}))
}

fn console_track_bypass(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::console::{set_track_bypass, track_bypassed};

    let command = "mix.console_track_bypass";
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if e.session().track(track).is_none_or(|track| track.kind != soundcraft_model::TrackKind::Audio) {
        return Err(bad(command, "select an audio track"));
    }
    let current = track_bypassed(&e.session().edit, track);
    let bypass = match p.get("bypass") {
        Some(bypass) => bypass.as_bool().ok_or_else(|| bad(command, "`bypass` must be a boolean"))?,
        None => current,
    };
    if bypass != current {
        set_track_bypass(&mut e.session_mut().edit, track, bypass);
    }
    Ok(json!({"track": track, "bypass": bypass}))
}

fn insert(e: &mut Engine, p: &Value) -> Result<Value> {
    let plugin = str_param(p, "plugin").ok_or_else(|| bad("mix.insert", "`plugin` required"))?.to_string();
    let info = super::clap::plugin_info(&plugin).ok_or_else(|| bad("mix.insert", format!("unknown plugin `{plugin}`")))?;
    let t = tracks_required(e, "mix.insert", p)?.first().copied().ok_or_else(|| bad("mix.insert", "no track"))?;
    let explicit = optional_slot(p, "mix.insert", INSERT_SLOTS)?;
    let auto_arm = match p.get("auto_arm") {
        Some(value) => value.as_bool().ok_or_else(|| bad("mix.insert", "`auto_arm` must be a boolean"))?,
        None => false,
    };
    let s = e.session_mut();
    let tr = s.track_mut(t).ok_or_else(|| bad("mix.insert", "no track"))?;
    let slot =
        explicit.or_else(|| tr.mixer.inserts.iter().position(Option::is_none)).ok_or_else(|| bad("mix.insert", "all insert slots are in use"))?;
    let mut ins = Insert::new(info.id);
    if let Some(name) = str_param(p, "preset") {
        ins.preset = name.to_owned();
    }
    for pi in info.params {
        ins.params.insert(pi.id.to_string(), pi.default);
    }
    if let Some(obj) = p.get("params").and_then(Value::as_object) {
        for (k, v) in obj {
            let Some(pi) = info.params.iter().find(|x| x.id == k) else {
                return Err(bad("mix.insert", format!("`{plugin}` has no parameter `{k}`")));
            };
            let val = v.as_f64().map_or(pi.default, |f| (f as f32).clamp(pi.min, pi.max));
            ins.params.insert(k.clone(), val);
        }
    }
    if let Some(sl) = tr.mixer.inserts.get_mut(slot) {
        *sl = Some(ins);
    }
    sidechain::set_insert_key(&mut s.edit, t, slot, None);
    soundcraft_model::multi_mono::set_settings(&mut s.edit, t, slot, Default::default());
    soundcraft_model::plugin_aux::clear_slot(&mut s.edit, t, Some(slot));
    let arm_prefix = plugin_automation_arm_prefix(t, slot);
    s.edit.flags.retain(|key| !key.starts_with(&arm_prefix));
    if auto_arm {
        for param in info.params.iter().filter(|param| soundcraft_dsp::insert_automation_eligible(info.id, param)) {
            s.edit.set_flag(&plugin_automation_arm_flag(t, slot, param.id), true);
        }
    }
    Ok(json!({"track": t, "slot": slot, "plugin": info.id}))
}

fn ignore_reported_delay(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "mix.ignore_reported_delay";
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if e.session().track(track).is_none_or(|track| track.kind == soundcraft_model::TrackKind::Vca) {
        return Err(bad(command, "select a track with audio processing"));
    }
    let flag = soundcraft_model::ignore_reported_delay_flag(track);
    let current = e.session().edit.flag(&flag);
    let value = match p.get("value") {
        Some(value) => value.as_bool().ok_or_else(|| bad(command, "`value` must be a boolean"))?,
        None => !current,
    };
    if value != current {
        e.session_mut().edit.set_flag(&flag, value);
    }
    Ok(json!({"track": track, "ignored": value}))
}

fn force_monitor_compensation(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "mix.force_monitor_compensation";
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if e.session().track(track).is_none_or(|track| track.kind != soundcraft_model::TrackKind::Audio) {
        return Err(bad(command, "select an audio track"));
    }
    let flag = soundcraft_model::force_monitor_compensation_flag(track);
    let current = e.session().edit.flag(&flag);
    let value = match p.get("value") {
        Some(value) => value.as_bool().ok_or_else(|| bad(command, "`value` must be a boolean"))?,
        None => !current,
    };
    if value != current {
        e.session_mut().edit.set_flag(&flag, value);
    }
    Ok(json!({"track": track, "forced": value}))
}

fn manual_delay(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "mix.manual_delay";
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    if e.session().track(track).is_none_or(|track| !soundcraft_model::supports_manual_delay(track.kind)) {
        return Err(bad(command, "select a track with parallel delay compensation"));
    }
    let current = soundcraft_model::manual_delay(&e.session().edit, track);
    let max = soundcraft_model::MAX_DELAY_COMPENSATION_SAMPLES;
    let samples = match p.get("samples") {
        Some(value) => value
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .filter(|value| (-max..=max).contains(value))
            .ok_or_else(|| bad(command, format!("`samples` must be a whole number from {} to {max}", -max)))?,
        None => current.0,
    };
    let bypassed = match p.get("bypass") {
        Some(value) => value.as_bool().ok_or_else(|| bad(command, "`bypass` must be a boolean"))?,
        None => current.1,
    };
    if (samples, bypassed) != current {
        soundcraft_model::set_manual_delay(&mut e.session_mut().edit, track, samples, bypassed);
    }
    Ok(json!({"track": track, "samples": samples, "bypass": bypassed}))
}

fn insert_remove(e: &mut Engine, p: &Value) -> Result<Value> {
    let (t, slot) = track_slot(e, p, "mix.insert_remove", INSERT_SLOTS)?;
    let s = e.session_mut();
    if let Some(tr) = s.track_mut(t)
        && let Some(insert) = tr.mixer.inserts.get_mut(slot)
    {
        *insert = None;
        sidechain::set_insert_key(&mut s.edit, t, slot, None);
        soundcraft_model::multi_mono::set_settings(&mut s.edit, t, slot, Default::default());
        soundcraft_model::plugin_aux::clear_slot(&mut s.edit, t, Some(slot));
        let prefix = plugin_automation_arm_prefix(t, slot);
        s.edit.flags.retain(|key| !key.starts_with(&prefix));
    }
    Ok(json!({}))
}

fn insert_key(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.insert_key";
    let (track, slot) = track_slot(e, p, id, INSERT_SLOTS)?;
    let session = e.session();
    let supported = session.track(track).is_some_and(|track| {
        track.mixer.inserts.get(slot).and_then(Option::as_ref).is_some_and(|insert| sidechain::supports_insert_key(track.kind, &insert.plugin))
    });
    if !supported {
        return Err(bad(id, "choose a built-in compressor insert on an Aux Input or Routing Folder"));
    }
    let current = sidechain::insert_key(&session.edit, track, slot);
    let bus = match p.get("bus") {
        None => return Ok(json!({"track": track, "slot": slot, "bus": current})),
        Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .map(soundcraft_model::BusId)
                .filter(|&bus| session.bus(bus).is_some_and(|bus| sidechain::supports_key_format(bus.format)))
                .ok_or_else(|| bad(id, "choose an existing mono or stereo key bus"))?,
        ),
    };
    if current != bus {
        sidechain::set_insert_key(&mut e.session_mut().edit, track, slot, bus);
    }
    Ok(json!({"track": track, "slot": slot, "bus": bus}))
}

fn insert_active(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.insert_active";
    let (track, slot) = track_slot(e, p, id, INSERT_SLOTS)?;
    let insert = e
        .session()
        .track(track)
        .and_then(|track| track.mixer.inserts.get(slot))
        .and_then(Option::as_ref)
        .ok_or_else(|| bad(id, "empty insert slot"))?;
    let active = p.get("value").map(|v| v.as_bool().ok_or_else(|| bad(id, "`value` must be a boolean"))).transpose()?.unwrap_or(!insert.active);
    if active != insert.active
        && let Some(insert) = e.session_mut().track_mut(track).and_then(|track| track.mixer.inserts.get_mut(slot)).and_then(Option::as_mut)
    {
        insert.active = active;
    }
    Ok(json!({"track": track, "slot": slot, "active": active}))
}

fn hardware_insert(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::hardware_insert as hardware;
    const ID: &str = "mix.hardware_insert";
    let (track, slot) = track_slot(e, p, ID, INSERT_SLOTS)?;
    let number = |key: &str| {
        p.get(key)
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| bad(ID, format!("a whole number is required for {key}")))
    };
    let output = number("send")?;
    let input = number("return")?;
    let ports = hardware::Ports {
        send: output.checked_sub(1).ok_or_else(|| bad(ID, "output numbering starts at one"))?,
        input: input.checked_sub(1).ok_or_else(|| bad(ID, "input numbering starts at one"))?,
        latency: number("latency")?,
    };
    let session = e.session();
    let owner = session.track(track).ok_or_else(|| bad(ID, "choose an audio track"))?;
    let width = hardware::width(owner).filter(|_| !owner.frozen).ok_or_else(|| bad(ID, "choose an unfrozen mono or stereo audio track"))?;
    if !ports.in_bounds(width) {
        return Err(bad(ID, "the hardware channel range or latency is out of range"));
    }
    if hardware::output_reserved(session, ports, width) {
        return Err(bad(ID, "choose dedicated hardware outputs outside monitor, send, audition and timecode paths"));
    }
    let conflict = session.tracks.iter().filter_map(|other| hardware::width(other).map(|w| (other, w))).any(|(other, w)| {
        other.mixer.inserts.iter().enumerate().any(|(index, insert)| {
            let Some(assigned) = insert.as_ref().and_then(hardware::Ports::of) else { return false };
            if other.id == track {
                index != slot
            } else {
                hardware::overlaps((ports.send, width), (assigned.send, w)) || hardware::overlaps((ports.input, width), (assigned.input, w))
            }
        })
    });
    if conflict {
        return Err(bad(ID, "use one hardware insert per track and separate send and return ranges for each insert"));
    }
    let session = e.session_mut();
    let owner = session.track_mut(track).ok_or_else(|| bad(ID, "the track is no longer available"))?;
    let target = owner.mixer.inserts.get_mut(slot).ok_or_else(|| bad(ID, "the insert slot is no longer available"))?;
    let mut insert = target.take().filter(|insert| insert.plugin == hardware::ID).unwrap_or_else(|| Insert::new(hardware::ID));
    ports.save(&mut insert);
    *target = Some(insert);
    sidechain::set_insert_key(&mut session.edit, track, slot, None);
    soundcraft_model::multi_mono::set_settings(&mut session.edit, track, slot, Default::default());
    soundcraft_model::plugin_aux::clear_slot(&mut session.edit, track, Some(slot));
    let prefix = plugin_automation_arm_prefix(track, slot);
    session.edit.flags.retain(|key| !key.starts_with(&prefix));
    Ok(json!({"track":track,"slot":slot,"send":output,"return":input,"latency":ports.latency}))
}

fn insert_bypass(e: &mut Engine, p: &Value) -> Result<Value> {
    let (t, slot) = track_slot(e, p, "mix.insert_bypass", INSERT_SLOTS)?;
    let val = p.get("value").and_then(Value::as_bool);
    let s = e.session_mut();
    let ins = s
        .track_mut(t)
        .and_then(|tr| tr.mixer.inserts.get_mut(slot))
        .and_then(Option::as_mut)
        .ok_or_else(|| bad("mix.insert_bypass", "empty slot"))?;
    ins.bypass = val.unwrap_or(!ins.bypass);
    Ok(json!({"bypass": ins.bypass}))
}

fn gr_meter_rule(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.gr_meter_rule";
    let current = e.session().edit.flag(GR_COMBINED);
    let combined = match p.get("rule") {
        None => current,
        Some(Value::String(rule)) if rule == "compressor" => false,
        Some(Value::String(rule)) if rule == "combined" => true,
        Some(_) => return Err(bad(CMD, "choose `compressor` or `combined`")),
    };
    if combined != current {
        e.session_mut().edit.set_flag(GR_COMBINED, combined);
    }
    Ok(json!({"rule": if combined { "combined" } else { "compressor" }}))
}

fn meter_source(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.meter_source";
    let current = e
        .session()
        .edit
        .values
        .get("meter.source_bus")
        .and_then(|id| u64::try_from(*id as u64).ok())
        .and_then(|id| e.session().bus(BusId(id)).map(|bus| bus.name.clone()));
    match p.get("path") {
        None => Ok(json!({"path": current})),
        Some(Value::Null) => {
            e.session_mut().edit.values.remove("meter.source_bus");
            Ok(json!({"path": null}))
        }
        Some(Value::String(name)) => {
            let bus = e.session().bus_by_name(name).ok_or_else(|| bad(CMD, format!("no bus named `{name}`")))?.id;
            let bus_name = e.session().bus(bus).map_or_else(String::new, |bus| bus.name.clone());
            e.session_mut().edit.values.insert("meter.source_bus".into(), bus.0 as f64);
            Ok(json!({"path": bus_name}))
        }
        Some(_) => Err(bad(CMD, "`path` must name a bus or be null")),
    }
}

fn monitor_level(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "mix.monitor_level";
    let tracks = tracks_required(e, CMD, p)?;
    let read = |session: &Session, id: TrackId, key: &str| {
        session.edit.values.get(&format!("{key}{}", id.0)).copied().map_or(0.0, |db| db.clamp(-144.0, 12.0) as f32)
    };
    let level = |key: &str| -> Result<Option<f32>> {
        p.get(key)
            .map(|value| {
                value
                    .as_f64()
                    .filter(|db| db.is_finite() && (-144.0..=12.0).contains(db))
                    .map(|db| Some(db as f32))
                    .ok_or_else(|| bad(CMD, format!("`{key}` must be between -144 and 12 dB")))
            })
            .unwrap_or(Ok(None))
    };
    let playback = level("playback_db")?;
    let record = level("record_db")?;
    let linked = p.get("linked").map(|value| value.as_bool().ok_or_else(|| bad(CMD, "`linked` must be a boolean"))).transpose()?;
    let mut report = Vec::new();
    for id in tracks {
        let mut playback_db = read(e.session(), id, "monitor.playback.");
        let mut record_db = read(e.session(), id, "monitor.record.");
        let mut is_linked = p.get("linked").is_none() && e.session().edit.flag(&format!("monitor.link.{}", id.0));
        if let Some(linked) = linked {
            is_linked = linked;
        }
        if is_linked {
            if let Some(pb) = playback {
                playback_db = pb;
                record_db = pb;
            } else if let Some(rec) = record {
                record_db = rec;
                playback_db = rec;
            } else {
                record_db = playback_db;
            }
        } else {
            if let Some(pb) = playback {
                playback_db = pb;
            }
            if let Some(rec) = record {
                record_db = rec;
            }
        }
        let s = e.session_mut();
        s.edit.values.insert(format!("monitor.playback.{}", id.0), f64::from(playback_db));
        s.edit.values.insert(format!("monitor.record.{}", id.0), f64::from(record_db));
        s.edit.set_flag(&format!("monitor.link.{}", id.0), is_linked);
        report.push(json!({"track": id, "playback_db": playback_db, "record_db": record_db, "linked": is_linked}));
    }
    Ok(json!({"tracks": report}))
}

fn plugin_arm(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.plugin_arm";
    let (track, slot) = track_slot(e, p, id, INSERT_SLOTS)?;
    let param = str_param(p, "param").ok_or_else(|| bad(id, "`param` required"))?;
    let ins = e.session().track(track).and_then(|t| t.mixer.inserts.get(slot)).and_then(Option::as_ref).ok_or_else(|| bad(id, "empty slot"))?;
    let eligible = soundcraft_dsp::plugin_info(&ins.plugin)
        .and_then(|info| info.param(param))
        .is_some_and(|param| soundcraft_dsp::insert_automation_eligible(&ins.plugin, param));
    if !eligible {
        return Err(bad(id, "parameter does not support live automation"));
    }
    let flag = plugin_automation_arm_flag(track, slot, param);
    let current = e.session().edit.flag(&flag);
    let value = match p.get("value") {
        None => current,
        Some(v) => v.as_bool().ok_or_else(|| bad(id, "`value` must be a boolean"))?,
    };
    if value != current {
        e.session_mut().edit.set_flag(&flag, value);
    }
    Ok(json!({"value": value}))
}

fn plugin_protect(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.plugin_protect";
    let (track, slot) = track_slot(e, p, id, INSERT_SLOTS)?;
    if e.session().track(track).and_then(|t| t.mixer.inserts.get(slot)).and_then(Option::as_ref).is_none() {
        return Err(bad(id, "empty slot"));
    }
    let flag = plugin_automation_protected_flag(track, slot);
    let current = e.session().edit.flag(&flag);
    let value = match p.get("value") {
        None => current,
        Some(v) => v.as_bool().ok_or_else(|| bad(id, "`value` must be a boolean"))?,
    };
    if value != current {
        e.session_mut().edit.set_flag(&flag, value);
    }
    Ok(json!({"value": value}))
}

fn insert_param(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.insert_param";
    let (t, slot) = track_slot(e, p, id, INSERT_SLOTS)?;
    let param = str_param(p, "param").ok_or_else(|| bad(id, "`param` required"))?;
    let value = p.get("value").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(id, "`value` must be a number"))? as f32;
    let tr = e.session().track(t).ok_or_else(|| bad(id, "no track"))?;
    let ins = tr.mixer.inserts.get(slot).and_then(Option::as_ref).ok_or_else(|| bad(id, "empty slot"))?;
    let info = super::clap::plugin_info(&ins.plugin).ok_or_else(|| bad(id, "unknown plugin"))?;
    let pi = info.param(param).ok_or_else(|| bad(id, format!("`{}` has no parameter `{param}`", info.id)))?;
    let v = value.clamp(pi.min, pi.max);
    let writing = bool_or(p, "gesture", false)
        && e.transport.playing
        && soundcraft_dsp::insert_automation_eligible(&ins.plugin, pi)
        && plugin_automation_write_enabled(&e.session().edit, tr, ins, slot, param);
    let at = writing.then_some(e.transport.position.max(0));
    let from = if writing { position_param(e, id, p, "from")? } else { None };
    let plugin = ins.plugin.clone();
    let s = e.session_mut();
    let tr = s.track_mut(t).ok_or_else(|| bad(id, "no track"))?;
    let ins = tr.mixer.inserts.get_mut(slot).and_then(Option::as_mut).ok_or_else(|| bad(id, "empty slot"))?;
    ins.params.insert(param.into(), v);
    if let Some(at) = at {
        let lane = tr.lane_mut(&AutoParam::Plugin { slot: slot as u8, param: param.into() });
        if let Some(from) = from {
            lane.clear_range(from.saturating_add(1), at);
        }
        lane.set_point(at, v);
    }
    set_grouped(s, t, soundcraft_model::INSERT_PARAM_GROUP_ATTRIBUTES[slot], |track| {
        if track.id != t
            && let Some(insert) = track.mixer.inserts.get_mut(slot).and_then(Option::as_mut)
            && insert.plugin == plugin
        {
            insert.params.insert(param.into(), v);
        }
    });
    Ok(if let Some(at) = at { json!({"value": v, "automation_at": at}) } else { json!({"value": v}) })
}

/// Apply many parameters at once (preset recall); values are clamped. Unknown ids and
/// non-numeric values are errors, not silent no-ops: a typo must not look like success.
fn insert_params(e: &mut Engine, p: &Value) -> Result<Value> {
    let (t, slot) = track_slot(e, p, "mix.insert_params", INSERT_SLOTS)?;
    let obj = p.get("params").and_then(Value::as_object).cloned().ok_or_else(|| bad("mix.insert_params", "`params` must be an object"))?;
    let preset = str_param(p, "preset").map(str::to_string);
    let s = e.session_mut();
    let ins = s
        .track_mut(t)
        .and_then(|tr| tr.mixer.inserts.get_mut(slot))
        .and_then(Option::as_mut)
        .ok_or_else(|| bad("mix.insert_params", "empty slot"))?;
    let info = super::clap::plugin_info(&ins.plugin).ok_or_else(|| bad("mix.insert_params", "unknown plugin"))?;
    let mut unknown: Vec<&str> = Vec::new();
    let mut non_numeric: Vec<&str> = Vec::new();
    for (k, v) in &obj {
        if !info.params.iter().any(|x| x.id == k.as_str()) {
            unknown.push(k.as_str());
        } else if v.as_f64().is_none_or(|f| !f.is_finite()) {
            non_numeric.push(k.as_str());
        }
    }
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(bad("mix.insert_params", format!("`{}` has no parameter(s): {}", info.id, unknown.join(", "))));
    }
    if !non_numeric.is_empty() {
        non_numeric.sort_unstable();
        return Err(bad("mix.insert_params", format!("parameter(s) need a numeric value: {}", non_numeric.join(", "))));
    }
    let mut n = 0;
    for (k, v) in obj {
        if let (Some(pi), Some(f)) = (info.params.iter().find(|x| x.id == k), v.as_f64().filter(|f| f.is_finite())) {
            ins.params.insert(k, (f as f32).clamp(pi.min, pi.max));
            n += 1;
        }
    }
    if let Some(name) = preset {
        ins.preset = name;
    }
    Ok(json!({"set": n, "track": t, "slot": slot}))
}

fn send(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::Route;
    let id = "mix.send";
    let t = tracks_required(e, id, p)?.first().copied().ok_or_else(|| bad(id, "no track"))?;
    let explicit = optional_slot(p, id, SEND_SLOTS)?;
    let session = e.session();
    let (route, result) = match (str_param(p, "bus"), str_param(p, "output")) {
        (Some(name), None) => {
            let bus = session.bus_by_name(name).ok_or_else(|| bad(id, format!("no bus named \"{name}\"")))?;
            (Route::Bus(bus.id), json!({"bus": bus.id}))
        }
        (None, Some(name)) => {
            let output = session
                .outputs
                .iter()
                .find(|output| output.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| bad(id, format!("no output named \"{name}\"")))?;
            (Route::Hardware(output.name.clone()), json!({"output": output.name}))
        }
        _ => return Err(bad(id, "specify a bus or a physical output")),
    };
    let tr = e.session_mut().track_mut(t).ok_or_else(|| bad(id, "no track"))?;
    let slot = explicit.or_else(|| tr.mixer.sends.iter().position(Option::is_none)).ok_or_else(|| bad(id, "all send slots are in use"))?;
    if let Some(destination) = tr.mixer.sends.get_mut(slot) {
        assign_send(destination, route, p);
    }
    let mut result = result;
    result["slot"] = json!(slot);
    Ok(result)
}

fn assign_send(destination: &mut Option<SendSlot>, route: soundcraft_model::Route, p: &Value) {
    // Re-targeting an existing send keeps its level, pan, mute and pre/post setting.
    let send = destination.get_or_insert_with(|| SendSlot::new(route.clone()));
    send.target = route;
    send.level_db = f32_or(p, "level_db", send.level_db).clamp(-144.0, 12.0);
    send.pre_fader = bool_or(p, "pre_fader", send.pre_fader);
}

fn send_to_new_aux(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::{ChannelFormat, Route, TrackKind};
    let id = "mix.send_to_new_aux";
    let (source, slot) = track_slot(e, p, id, SEND_SLOTS)?;
    let name = str_param(p, "name").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(id, "`name` required"))?;
    let format = match p.get("format") {
        None => ChannelFormat::Stereo,
        Some(value) => value
            .as_str()
            .and_then(ChannelFormat::from_id)
            .filter(|format| matches!(format, ChannelFormat::Mono | ChannelFormat::Stereo))
            .ok_or_else(|| bad(id, "choose a mono or stereo Aux return"))?,
    };
    let session = e.session();
    let track = session.track(source).ok_or_else(|| bad(id, "no source track"))?;
    if matches!(track.kind, TrackKind::Master | TrackKind::Vca | TrackKind::Video) {
        return Err(bad(id, "this track cannot feed an Aux return"));
    }
    let new_send = track.mixer.sends.get(slot).ok_or_else(|| bad(id, "missing send slot"))?.is_none();
    let name = session.unique_track_name(name);
    if name.chars().count() > soundcraft_model::MAX_NAME_CHARS {
        return Err(bad(id, format!("an Aux name can have at most {} characters", soundcraft_model::MAX_NAME_CHARS)));
    }
    if session.bus_by_name(&name).is_some() {
        return Err(bad(id, format!("a bus named `{name}` already exists")));
    }

    let s = e.session_mut();
    let bus = s.add_bus(&name, format);
    let auxiliary = s.add_track(TrackKind::Aux, format, Some(&name));
    if let Some(aux) = s.track_mut(auxiliary) {
        aux.mixer.input = Route::Bus(bus);
    }
    if let Some(send) = s.track_mut(source).and_then(|track| track.mixer.sends.get_mut(slot)) {
        assign_send(send, Route::Bus(bus), p);
    }
    Ok(json!({"track": source, "slot": slot, "aux": auxiliary, "bus": bus, "new_send": new_send}))
}

fn send_to_aux(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::{Route, TrackKind, send_aux_destination_available};
    let id = "mix.send_to_aux";
    let (source, slot) = track_slot(e, p, id, SEND_SLOTS)?;
    let auxiliary = super::track_param(e, id, p, "aux")?.ok_or_else(|| bad(id, "`aux` required"))?;
    let s = e.session();
    let target = s.track(auxiliary).ok_or_else(|| bad(id, "no such Aux return"))?;
    if !send_aux_destination_available(s, source, target) {
        return Err(bad(id, "choose an active Aux return with an unassigned input or a matching bus"));
    }
    let source_track = s.track(source).ok_or_else(|| bad(id, "no source track"))?;
    if matches!(source_track.kind, TrackKind::Master | TrackKind::Vca | TrackKind::Video) {
        return Err(bad(id, "this track cannot feed an Aux return"));
    }
    let existing_send = source_track.mixer.sends.get(slot).ok_or_else(|| bad(id, "missing send slot"))?;
    let new_send = existing_send.is_none();
    let target_format = target.format;
    let route = target.mixer.input.clone();
    let target_name = target.name.clone();

    let s = e.session_mut();
    let bus = if let Route::Bus(bus) = route {
        bus
    } else {
        let base = format!("{target_name} Input");
        let bus_name =
            std::iter::once(base.clone()).chain((2..).map(|n| format!("{base} {n}"))).find(|name| s.bus_by_name(name).is_none()).unwrap_or(base);
        let bus = s.add_bus(&bus_name, target_format);
        if let Some(target) = s.track_mut(auxiliary) {
            target.mixer.input = Route::Bus(bus);
        }
        bus
    };
    if let Some(send) = s.track_mut(source).and_then(|track| track.mixer.sends.get_mut(slot)) {
        assign_send(send, Route::Bus(bus), p);
    }
    Ok(json!({"track": source, "slot": slot, "aux": auxiliary, "bus": bus, "new_send": new_send}))
}

fn bus_users(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::{BusId, Route, track_uses_bus};
    let s = e.session();
    let bus = p
        .get("bus")
        .and_then(|bus| bus.as_u64().and_then(|id| s.bus(BusId(id))).or_else(|| bus.as_str().and_then(|name| s.bus_by_name(name))))
        .ok_or_else(|| bad("mix.bus_users", "`bus` must identify an existing session bus"))?;
    let route = Route::Bus(bus.id);
    let tracks: Vec<_> = s
        .tracks
        .iter()
        .filter(|track| track_uses_bus(track, bus.id))
        .map(|track| {
            let sends: Vec<_> = track
                .mixer
                .sends
                .iter()
                .enumerate()
                .filter_map(|(slot, send)| send.as_ref().filter(|send| send.target == route).map(|_| slot))
                .collect();
            json!({"track": track.id, "name": track.name, "input": track.mixer.input == route, "output": track.mixer.output == route, "sends": sends})
        })
        .collect();
    Ok(json!({"bus": bus.id, "name": bus.name, "tracks": tracks}))
}

fn transfer_send(e: &mut Engine, p: &Value, copy: bool) -> Result<Value> {
    use soundcraft_model::{Route, inactive_send_flag, send_automation_slot, send_transfer_destination_available};
    let id = if copy { "mix.send_copy" } else { "mix.send_move" };
    let (from, slot) = track_slot(e, p, id, SEND_SLOTS)?;
    let to = super::track_param(e, id, p, "to_track")?.unwrap_or(from);
    let to_slot = slot_of(p, "to_slot", SEND_SLOTS).ok_or_else(|| bad(id, "`to_slot` must name a send slot"))?;
    let s = e.session();
    let source = s.track(from).ok_or_else(|| bad(id, "no source track"))?;
    let send = source.mixer.sends.get(slot).and_then(Option::as_ref).ok_or_else(|| bad(id, "empty source slot"))?;
    let route_exists = match &send.target {
        Route::Bus(bus) => s.bus(*bus).is_some(),
        Route::Hardware(name) => s.outputs.iter().any(|output| output.name == *name),
        _ => false,
    };
    if !route_exists {
        return Err(bad(id, "source send must route to an existing bus or physical output"));
    }
    let destination = s.track(to).ok_or_else(|| bad(id, "no destination track"))?;
    if !send_transfer_destination_available(destination, to_slot) {
        return Err(bad(id, "destination must support sends and have an empty slot with no recorded automation"));
    }

    let source_flag = inactive_send_flag(from, slot);
    let inactive = s.edit.flag(&source_flag);
    let source_link = soundcraft_model::stereo_send_pan_link_flag(from, slot);
    let linked = s.edit.flag(&source_link);
    let send = send.clone();
    let lanes: Vec<_> = source
        .automation
        .iter()
        .filter(|lane| send_automation_slot(&lane.param) == Some(slot))
        .cloned()
        .map(|mut lane| {
            lane.param = match lane.param {
                AutoParam::SendLevel(_) => AutoParam::SendLevel(to_slot as u8),
                AutoParam::SendPan(_) => AutoParam::SendPan(to_slot as u8),
                AutoParam::SendMute(_) => AutoParam::SendMute(to_slot as u8),
                _ => soundcraft_model::send_trim_param(to_slot),
            };
            lane
        })
        .collect();
    let s = e.session_mut();
    if !copy {
        let source = s.track_mut(from).ok_or_else(|| bad(id, "no source track"))?;
        source.mixer.sends[slot] = None;
        source.automation.retain(|lane| send_automation_slot(&lane.param) != Some(slot));
        s.edit.set_flag(&source_flag, false);
        s.edit.set_flag(&source_link, false);
    }
    let destination = s.track_mut(to).ok_or_else(|| bad(id, "no destination track"))?;
    destination.mixer.sends[to_slot] = Some(send);
    destination.automation.retain(|lane| send_automation_slot(&lane.param) != Some(to_slot));
    destination.automation.extend(lanes);
    s.edit.set_flag(&inactive_send_flag(to, to_slot), inactive);
    s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(to, to_slot), linked);
    Ok(json!({"track": to, "slot": to_slot}))
}

fn send_active(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.send_active";
    let (track, slot) = track_slot(e, p, id, SEND_SLOTS)?;
    let session = e.session();
    if session.track(track).and_then(|track| track.mixer.sends.get(slot)).and_then(Option::as_ref).is_none() {
        return Err(bad(id, "empty send slot"));
    }
    let flag = soundcraft_model::inactive_send_flag(track, slot);
    let current = !session.edit.flag(&flag);
    let active = p.get("active").map(|v| v.as_bool().ok_or_else(|| bad(id, "`active` must be a boolean"))).transpose()?.unwrap_or(current);
    if active != current {
        e.session_mut().edit.set_flag(&flag, !active);
    }
    Ok(json!({"active": active}))
}

fn send_level(e: &mut Engine, p: &Value) -> Result<Value> {
    let (t, slot) = track_slot(e, p, "mix.send_level", SEND_SLOTS)?;
    let linked = p
        .get("follow_main_pan")
        .map(|value| value.as_bool().ok_or_else(|| bad("mix.send_level", "`follow_main_pan` must be a boolean")))
        .transpose()?;
    let link_flag = soundcraft_model::stereo_send_pan_link_flag(t, slot);
    let s = e.session_mut();
    let sl = s
        .track_mut(t)
        .and_then(|tr| tr.mixer.sends.get_mut(slot))
        .and_then(Option::as_mut)
        .ok_or_else(|| bad("mix.send_level", "empty send slot"))?;
    let delta = p.get("db").and_then(Value::as_f64).map(|db| {
        let previous = sl.level_db;
        sl.level_db = (db as f32).clamp(-144.0, 12.0);
        sl.level_db - previous
    });
    if let Some(v) = p.get("pan").and_then(Value::as_f64) {
        sl.pan = (v as f32).clamp(-1.0, 1.0);
    }
    if let Some(m) = p.get("mute").and_then(Value::as_bool) {
        sl.mute = m;
    }
    if let Some(m) = p.get("pre_fader").and_then(Value::as_bool) {
        sl.pre_fader = m;
    }
    let send = sl.clone();
    if let Some(linked) = linked {
        s.edit.set_flag(&link_flag, linked);
    }
    if let Some(delta) = delta.filter(|delta| delta.is_finite() && *delta != 0.0) {
        set_grouped(s, t, soundcraft_model::SEND_LEVEL_GROUP_ATTRIBUTES[slot], |track| {
            if track.id != t
                && let Some(send) = track.mixer.sends.get_mut(slot).and_then(Option::as_mut)
            {
                send.level_db = (send.level_db + delta).clamp(-144.0, 12.0);
            }
        });
    }
    Ok(json!({"send": send, "stereo_follow_main_pan": s.edit.flag(&link_flag)}))
}

fn lane_param(p: &Value, cmd: &str) -> Result<AutoParam> {
    str_param(p, "param").map_or(Ok(AutoParam::Volume), |s| AutoParam::parse(s).ok_or_else(|| bad(cmd, format!("unknown automation param `{s}`"))))
}

/// With `from` (a write pass's previous point), the points between `from` and `at` are removed first.
fn set_point(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "automation.set_point", p)?;
    let param = lane_param(p, "automation.set_point")?;
    let at = position_param(e, "automation.set_point", p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
    let from = position_param(e, "automation.set_point", p, "from")?;
    let v = p.get("value").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad("automation.set_point", "`value` required"))? as f32;
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            let lane = tr.lane_mut(&param);
            if let Some(from) = from {
                lane.clear_range(from.saturating_add(1), at);
            }
            lane.set_point(at, v);
        }
    }
    Ok(json!({"at": at, "value": v}))
}

fn insert_adjacent_point(e: &mut Engine, p: &Value, id: &str, next: bool) -> Result<Value> {
    let tracks = tracks_required(e, id, p)?;
    let param =
        p.get("param").map(|param| param.as_str().and_then(AutoParam::parse).ok_or_else(|| bad(id, "unknown automation parameter"))).transpose()?;
    let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start);
    if at < 0 {
        return Err(bad(id, "choose a nonnegative breakpoint position"));
    }
    let mut points = Vec::with_capacity(tracks.len());
    for track in tracks {
        let track = e.session().track(track).ok_or_else(|| bad(id, "no track"))?;
        let param = param.clone().or_else(|| AutoParam::parse(&track.view)).unwrap_or(AutoParam::Volume);
        let direction = if next { "next" } else { "previous" };
        let missing = || bad(id, format!("{} has no {direction} {} breakpoint", track.name, param.label()));
        let lane = track.lane(&param).ok_or_else(&missing)?;
        let Err(index) = lane.points.binary_search_by_key(&at, |point| point.at) else {
            return Err(bad(id, format!("{} already has a {} breakpoint at this position", track.name, param.label())));
        };
        let neighbor = if next { lane.points.get(index) } else { index.checked_sub(1).and_then(|index| lane.points.get(index)) };
        let value = neighbor.ok_or_else(missing)?.value;
        points.push((track.id, param, value));
    }
    let session = e.session_mut();
    for (track, param, value) in &points {
        if let Some(track) = session.track_mut(*track) {
            track.lane_mut(param).set_point(at, *value);
        }
    }
    Ok(json!({"at": at, "points": points.len()}))
}

fn volume_composite(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.volume_composite";
    let tracks = tracks_required(e, id, p)?;
    let session = e.session();
    let at = position_param(e, id, p, "at")?.unwrap_or(session.edit.selection.start);
    let mut values = Vec::with_capacity(tracks.len());
    for track in tracks {
        let track = session
            .track(track)
            .filter(|track| soundcraft_model::track_has_volume_trim(track))
            .ok_or_else(|| bad(id, "choose tracks with volume trim"))?;
        let sample = soundcraft_mix::FaderAutomation::new(track, &session.edit).at(at);
        values.push(json!({
            "track": track.id, "base_db": sample.base_db, "trim_db": sample.trim_db,
            "effective_db": sample.effective_db, "gain": sample.gain,
        }));
    }
    Ok(json!({"at": at, "tracks": values}))
}

/// Join one trim gesture sample to its predecessor. Anchors keep the untouched timeline on the
/// old curve, even when the new lane starts empty or the write ends between its old breakpoints.
fn write_volume_trim_point(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::{send_trim_param, send_trim_writes, volume_trim_param, volume_trim_writes};
    let id = "automation.write_volume_trim_point";
    let tracks = tracks_required(e, id, p)?;
    let slot = p.get("slot").map(|value| slot_value(value, SEND_SLOTS).ok_or_else(|| bad(id, "`slot` must name a send"))).transpose()?;
    let at = position_param(e, id, p, "at")?.ok_or_else(|| bad(id, "`at` required"))?.max(0);
    let from = position_param(e, id, p, "from")?;
    if from.is_some_and(|from| !(0..=at).contains(&from)) {
        return Err(bad(id, "`from` must be between zero and `at`"));
    }
    let db = p.get("db").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(id, "`db` required"))?.clamp(-144.0, 24.0) as f32;
    let restore = p
        .get("restore_db")
        .map(|value| value.as_f64().map(|value| value as f32).filter(|value| value.is_finite()).ok_or_else(|| bad(id, "`restore_db` must be finite")))
        .transpose()?;
    let session = e.session();
    if tracks.iter().any(|&id| {
        !session
            .track(id)
            .is_some_and(|track| slot.map_or_else(|| volume_trim_writes(&session.edit, track), |slot| send_trim_writes(session, track, slot)))
    }) {
        return Err(bad(id, "enable writing for the active Trim fader"));
    }
    let session = e.session_mut();
    let param = slot.map_or_else(volume_trim_param, send_trim_param);
    for t in tracks {
        let Some(track) = session.track_mut(t) else { continue };
        let lane = track.lane_mut(&param);
        let after = (at < soundcraft_time::MAX_POSITION).then(|| restore.unwrap_or_else(|| lane.value_at(at + 1, 0.0)));
        if let Some(from) = from {
            lane.clear_range(from.saturating_add(1), at);
        } else if at > 0 {
            lane.set_point(at - 1, lane.value_at(at - 1, 0.0));
        }
        if let Some(after) = after {
            lane.set_point(at + 1, after);
        }
        lane.set_point(at, db);
    }
    Ok(json!({"at": at, "db": db}))
}

fn write_mute_run(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.write_mute_run";
    let tracks = tracks_required(e, id, p)?;
    let start = position_param(e, id, p, "start")?.ok_or_else(|| bad(id, "`start` required"))?;
    let end = position_param(e, id, p, "end")?.ok_or_else(|| bad(id, "`end` required"))?;
    let muted = p.get("muted").and_then(Value::as_bool).ok_or_else(|| bad(id, "`muted` must be a boolean"))?;
    if start < 0 || end <= start {
        return Err(bad(id, "mute write requires a nonempty, nonnegative interval"));
    }
    let tracks: Vec<_> = tracks.into_iter().filter(|&track| !soundcraft_model::automation_write_safe(&e.session().edit, track)).collect();
    if tracks.is_empty() {
        return Err(bad(id, "the selected tracks are protected from automation writing"));
    }
    let s = e.session_mut();
    for track in tracks {
        let Some(track) = s.track_mut(track) else { continue };
        let base = f32::from(u8::from(track.mixer.mute));
        let lane = track.lane_mut(&AutoParam::Mute);
        let restore = lane.value_at(end, base);
        // A first point also determines the curve before it, so preserve that value explicitly.
        if start > 0 && lane.points.first().is_none_or(|pt| pt.at >= start) {
            lane.set_point(start - 1, lane.value_at(start - 1, base));
        }
        lane.clear_range(start, end);
        lane.set_point(start, f32::from(u8::from(muted)));
        lane.set_point(end, restore);
    }
    Ok(json!({}))
}

fn write_range(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "automation.write_range", p)?;
    let param = lane_param(p, "automation.write_range")?;
    let r = range_param(e, "automation.write_range", p)?;
    let v = p.get("value").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad("automation.write_range", "`value` required"))? as f32;
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            let def = current_value(tr, &param);
            tr.lane_mut(&param).write_range(r.start, r.end, v, def);
        }
    }
    Ok(json!({}))
}

/// The static (non-automated) value of a parameter on a track.
pub(crate) fn current_value(tr: &soundcraft_model::Track, param: &AutoParam) -> f32 {
    use soundcraft_model::surround_automation::SurroundLane;
    if let Some(lane) = SurroundLane::from_param(param) {
        return *lane.field(&mut SurroundLane::static_pan(tr));
    }
    match param {
        AutoParam::Volume => tr.mixer.volume_db,
        AutoParam::Pan(i) => tr.mixer.pan.get(usize::from(*i)).copied().unwrap_or(0.0),
        AutoParam::Mute => f32::from(u8::from(tr.mixer.mute)),
        AutoParam::SendLevel(i) => tr.mixer.sends.get(usize::from(*i)).and_then(Option::as_ref).map_or(-144.0, |s| s.level_db),
        AutoParam::SendPan(i) => tr.mixer.sends.get(usize::from(*i)).and_then(Option::as_ref).map_or(0.0, |s| s.pan),
        AutoParam::SendMute(i) => tr.mixer.sends.get(usize::from(*i)).and_then(Option::as_ref).map_or(0.0, |s| f32::from(u8::from(s.mute))),
        AutoParam::Plugin { slot, param } => {
            tr.mixer.inserts.get(usize::from(*slot)).and_then(Option::as_ref).and_then(|i| i.params.get(param).copied()).unwrap_or(0.0)
        }
    }
}

fn has_automation_capture(e: &Engine) -> std::result::Result<(), String> {
    if e.automation_capture.is_empty() { Err("capture automation values first".into()) } else { Ok(()) }
}

fn capture_parameter_available(track: &soundcraft_model::Track, param: &AutoParam) -> bool {
    match param {
        AutoParam::Volume | AutoParam::Mute => true,
        AutoParam::Pan(i) => track.mixer.pan.get(usize::from(*i)).is_some(),
        AutoParam::SendLevel(i) | AutoParam::SendPan(i) | AutoParam::SendMute(i) => {
            track.mixer.sends.get(usize::from(*i)).is_some_and(Option::is_some)
        }
        AutoParam::Plugin { slot, param } => {
            track.mixer.inserts.get(usize::from(*slot)).and_then(Option::as_ref).is_some_and(|ins| ins.params.contains_key(param))
        }
    }
}

fn automation_value_at(s: &Session, track: &soundcraft_model::Track, param: &AutoParam, at: soundcraft_time::Samples) -> f32 {
    let base = current_value(track, param);
    let read = if *param == AutoParam::Volume {
        soundcraft_model::automation_volume_reads(&s.edit, track)
    } else {
        !s.edit.flag(AUTOMATION_SUSPENDED) && track.mixer.automation_mode.reads()
    };
    let value = if read { track.lane(param).map_or(base, |lane| lane.value_at(at, base)) } else { base };
    if *param == AutoParam::Mute { base.max(value) } else { value }
}

fn capture_automation(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.capture_current";
    let tracks = tracks_required(e, id, p)?;
    let session = e.session();
    let at = position_param(e, id, p, "at")?.unwrap_or(if e.transport.playing { e.transport.position } else { session.edit.selection.start });
    let explicit = if let Some(parameters) = p.get("parameters") {
        let params = parameters.as_array().filter(|params| !params.is_empty()).ok_or_else(|| bad(id, "`parameters` must be a nonempty array"))?;
        let mut selected = Vec::new();
        for param in params {
            let param = param.as_str().and_then(AutoParam::parse).ok_or_else(|| bad(id, format!("unknown automation parameter {param}")))?;
            if !selected.contains(&param) {
                selected.push(param);
            }
        }
        Some(selected)
    } else {
        None
    };
    let mut snapshot = if bool_or(p, "append", false) { e.automation_capture.to_vec() } else { Vec::new() };
    for id_track in tracks {
        let track = session.track(id_track).ok_or_else(|| bad(id, "no track"))?;
        let shown = [AutoParam::parse(&track.view).unwrap_or(AutoParam::Volume)];
        for param in explicit.as_deref().unwrap_or(&shown) {
            if !capture_parameter_available(track, param) {
                return Err(bad(id, format!("{} has no {} control", track.name, param.label())));
            }
            let value = automation_value_at(session, track, param, at);
            let value = if matches!(param, AutoParam::Mute | AutoParam::SendMute(_)) { f32::from(u8::from(value >= 0.5)) } else { value };
            if let Some(saved) = snapshot.iter_mut().find(|saved| saved.track == id_track && saved.param == *param) {
                saved.value = value;
            } else {
                snapshot.push(crate::CapturedAutomation { track: id_track, param: param.clone(), value });
            }
        }
    }
    let count = snapshot.len();
    e.automation_capture = snapshot.into();
    Ok(json!({"controls": count, "at": at}))
}

fn punch_automation_capture(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.punch_capture";
    has_automation_capture(e).map_err(|why| bad(id, why))?;
    let range = range_param(e, id, p)?;
    if range.is_empty() || range.start < 0 {
        return Err(bad(id, "choose a nonempty, nonnegative automation range"));
    }
    let capture = checked_captured_controls(e, id)?;
    let s = e.session_mut();
    for control in capture.iter() {
        write_captured_control(s, control, range);
    }
    Ok(json!({"controls": capture.len()}))
}

fn punch_automation_capture_to_next(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.punch_capture_to_next";
    has_automation_capture(e).map_err(|why| bad(id, why))?;
    let start =
        position_param(e, id, p, "start")?.unwrap_or(if e.transport.playing { e.transport.position } else { e.session().edit.selection.start });
    if start < 0 {
        return Err(bad(id, "choose a nonnegative starting position"));
    }
    let capture = checked_captured_controls(e, id)?;
    let writes: Vec<_> = capture
        .iter()
        .filter_map(|control| {
            let lane = e.session().track(control.track)?.lane(&control.param)?;
            let next = lane.points.get(lane.points.partition_point(|point| point.at <= start))?;
            Some((control, soundcraft_time::Range::new(start, next.at)))
        })
        .collect();
    if writes.is_empty() {
        return Err(bad(id, "no captured control has a later breakpoint"));
    }
    let session = e.session_mut();
    let mut endpoints = Vec::with_capacity(writes.len());
    for (control, range) in writes {
        write_captured_control(session, control, range);
        endpoints.push(json!({"track": control.track, "param": control.param.label(), "end": range.end}));
    }
    Ok(json!({"start": start, "controls": endpoints.len(), "skipped": capture.len() - endpoints.len(), "endpoints": endpoints}))
}

fn checked_captured_controls(e: &Engine, id: &str) -> Result<std::sync::Arc<[crate::CapturedAutomation]>> {
    for control in e.automation_capture.iter() {
        let track = e.session().track(control.track).ok_or_else(|| bad(id, "a captured track no longer exists"))?;
        if !capture_parameter_available(track, &control.param) {
            return Err(bad(id, format!("{} no longer has its captured {} control", track.name, control.param.label())));
        }
    }
    Ok(std::sync::Arc::clone(&e.automation_capture))
}

fn write_captured_control(s: &mut Session, control: &crate::CapturedAutomation, range: soundcraft_time::Range) {
    if let Some(track) = s.track_mut(control.track) {
        let base = current_value(track, &control.param);
        write_automation_interval(track.lane_mut(&control.param), range, base, control.value);
    }
}

fn write_automation_interval(lane: &mut AutomationLane, range: soundcraft_time::Range, base: f32, value: f32) {
    let before = lane.value_at(range.start.saturating_sub(1), base);
    let restore = lane.points.binary_search_by_key(&range.end, |point| point.at).is_err().then(|| lane.value_at(range.end, base));
    lane.clear_range(range.start, range.end);
    if range.start > 0 {
        lane.set_point(range.start - 1, before);
    }
    lane.set_point(range.start, value);
    lane.set_point(range.end - 1, value);
    if let Some(value) = restore {
        lane.set_point(range.end, value);
    }
}

fn commit_volume_preview(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.commit_volume_preview";
    let range = range_param(e, id, p)?;
    if range.is_empty() || range.start < 0 {
        return Err(bad(id, "choose a nonempty, nonnegative automation range"));
    }
    let values = p.get("values").and_then(Value::as_array).filter(|values| !values.is_empty()).ok_or_else(|| bad(id, "no proposed values"))?;
    let mut changes = std::collections::BTreeMap::new();
    for entry in values {
        let track = track_param(e, id, entry, "track")?.ok_or_else(|| bad(id, "each value must name a track"))?;
        if e.session()
            .track(track)
            .is_some_and(|track| track.inactive || matches!(track.kind, soundcraft_model::TrackKind::Video | soundcraft_model::TrackKind::Folder))
        {
            return Err(bad(id, "preview requires an active fader"));
        }
        let value = entry.get("db").and_then(Value::as_f64).filter(|v| (-144.0..=12.0).contains(v)).ok_or_else(|| bad(id, "invalid fader value"))?;
        changes.insert(track, value as f32);
    }
    let s = e.session_mut();
    for (track, value) in &changes {
        if let Some(track) = s.track_mut(*track) {
            let base = track.mixer.volume_db;
            write_automation_interval(track.lane_mut(&AutoParam::Volume), range, base, *value);
        }
    }
    Ok(json!({"controls": changes.len()}))
}

fn clear_lane(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "automation.clear", p)?;
    let param = if str_param(p, "param").is_some() { Some(lane_param(p, "automation.clear")?) } else { None };
    let r = range_param(e, "automation.clear", p)?;
    let (a, b) = if r.is_empty() { (i64::MIN, i64::MAX) } else { (r.start, r.end) };
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            for l in &mut tr.automation {
                if param.as_ref().is_none_or(|x| x == &l.param) {
                    n += l.clear_range(a, b);
                }
            }
        }
    }
    Ok(json!({"removed": n}))
}

fn thin(e: &mut Engine, p: &Value, all: bool) -> Result<Value> {
    let tracks = if all { e.session().tracks.iter().map(|t| t.id).collect() } else { tracks_required(e, "automation.thin", p)? };
    let tol = f32_or(p, "tolerance", 0.1).clamp(0.0, 100.0);
    let (param, bounds) = if all {
        (None, None)
    } else {
        let id = "automation.thin";
        let param = p
            .get("param")
            .map(|value| value.as_str().and_then(AutoParam::parse).ok_or_else(|| bad(id, "unknown automation parameter")))
            .transpose()?;
        let start = position_param(e, id, p, "start")?;
        let end = position_param(e, id, p, "end")?;
        let bounds = match (start, end) {
            (None, None) => None,
            (Some(start), Some(end)) if start <= end => Some((start, end)),
            _ => return Err(bad(id, "both start and end must describe an ordered interval")),
        };
        (param, bounds)
    };
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            for lane in tr.automation.iter_mut().filter(|lane| param.as_ref().is_none_or(|param| &lane.param == param)) {
                n += match bounds {
                    Some((start, end)) => thin_interval(lane, start, end, tol),
                    None => lane.thin(tol),
                };
            }
        }
    }
    Ok(json!({"removed": n}))
}

/// Retain both boundary points so thinning leaves the curve outside the interval intact.
fn thin_interval(lane: &mut AutomationLane, start: i64, end: i64, tolerance: f32) -> usize {
    let first = lane.points.partition_point(|point| point.at < start);
    let last = lane.points.partition_point(|point| point.at <= end);
    let Some(points) = lane.points.get(first..last).filter(|points| points.len() >= 3) else { return 0 };
    let mut interval = AutomationLane { param: lane.param.clone(), points: points.to_vec(), enabled: lane.enabled };
    let removed = interval.thin(tolerance);
    if removed > 0 {
        lane.points.splice(first..last, interval.points);
    }
    removed
}

fn write_current(e: &mut Engine, p: &Value, all: bool) -> Result<Value> {
    let tracks = tracks_required(e, "automation.write_to_current", p)?;
    let r = range_param(e, "automation.write_to_current", p)?;
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            let params: Vec<AutoParam> = if all {
                let mut v = vec![AutoParam::Volume, AutoParam::Pan(0), AutoParam::Mute];
                v.extend(tr.automation.iter().map(|l| l.param.clone()));
                v.sort();
                v.dedup();
                v
            } else {
                vec![AutoParam::parse(&tr.view).unwrap_or(AutoParam::Volume)]
            };
            for param in params {
                let v = current_value(tr, &param);
                tr.lane_mut(&param).write_range(r.start, r.end, v, v);
            }
        }
    }
    Ok(json!({}))
}

/// Clip-gain envelope value in dB. An empty envelope contributes nothing, and the last point holds.
#[cfg(test)]
fn env_db(env: &[(i64, f32)], at: i64) -> f32 {
    let mut prev: Option<(i64, f32)> = None;
    for &(t, v) in env {
        if t >= at {
            return match prev {
                Some((pt, pv)) if t > pt => pv + (v - pv) * ((at - pt) as f32 / (t - pt) as f32),
                _ => v,
            };
        }
        prev = Some((t, v));
    }
    prev.map_or(0.0, |(_, v)| v)
}

/// Repeated lookups in one clip-gain envelope, each O(log n) instead of a walk from its start.
/// Gives exactly what walking the points in stored order gives, sorted or not: the first point
/// at or after `at` is the first whose running maximum position reaches `at`.
struct EnvLookup<'a> {
    env: &'a [(i64, f32)],
    /// Largest position among `env[..=i]`.
    reach: Vec<i64>,
}

impl<'a> EnvLookup<'a> {
    fn new(env: &'a [(i64, f32)]) -> Self {
        let reach = env
            .iter()
            .scan(i64::MIN, |m, &(t, _)| {
                *m = (*m).max(t);
                Some(*m)
            })
            .collect();
        EnvLookup { env, reach }
    }

    /// Value in dB at `at` (see `env_db`).
    fn db(&self, at: i64) -> f32 {
        let i = self.reach.partition_point(|&m| m < at);
        let Some(&(t, v)) = self.env.get(i) else { return self.env.last().map_or(0.0, |&(_, v)| v) };
        match i.checked_sub(1).and_then(|p| self.env.get(p)) {
            Some(&(pt, pv)) if t > pt => pv + (v - pv) * ((at - pt) as f32 / (t - pt) as f32),
            _ => v,
        }
    }
}

/// Fold the volume `lane` into the gain envelope of clip `c` over the selection `r`.
fn bake_volume_into_clip(c: &mut soundcraft_model::Clip, lane: &soundcraft_model::AutomationLane, base: f32, r: soundcraft_time::Range) {
    let delta = |at: i64| lane.value_at(at, base) - base;
    let sel0 = r.start.max(c.start);
    let sel1 = r.end.min(c.end());
    if sel1 <= sel0 {
        return;
    }
    let rel = |at: i64| at - c.start;
    let old_env = std::mem::take(&mut c.gain_env);
    let env = EnvLookup::new(&old_env);
    let env_db = |at: i64| env.db(at);
    let rel0 = rel(sel0);
    let rel1 = rel(sel1);
    // Later writes win, so the selection anchors replace any point they land on.
    let mut pts: Vec<(i64, f32)> = old_env.iter().copied().filter(|&(at, _)| at < rel0.saturating_sub(1) || (sel1 < c.end() && at > rel1)).collect();
    if rel0 > 0 {
        pts.push((rel0 - 1, env_db(rel0 - 1)));
    }
    pts.push((rel0, env_db(rel0) + delta(sel0)));
    for pt in lane.points.iter().filter(|pt| pt.at > sel0 && pt.at < sel1) {
        let at = rel(pt.at);
        pts.push((at, env_db(at) + delta(pt.at)));
    }
    // The clip's own gain points inside the selection keep their shape, offset by the lane.
    for &(at, _) in old_env.iter().filter(|&&(at, _)| at > rel0 && at < rel1) {
        pts.push((at, env_db(at) + delta(c.start.saturating_add(at))));
    }
    if sel1 - 1 > sel0 {
        let at = rel(sel1 - 1);
        pts.push((at, env_db(at) + delta(sel1 - 1)));
    }
    if sel1 < c.end() {
        pts.push((rel1, env_db(rel1)));
    }
    pts.sort_by_key(|p| p.0);
    let mut baked = Vec::new();
    for p in pts {
        if baked.last().is_some_and(|q: &(i64, f32)| q.0 == p.0) {
            baked.pop();
        }
        baked.push(p);
    }
    c.gain_env = baked;
}

/// Clear the volume lane over `r` when the clips all sit inside it, else hold the fader there.
fn reset_volume_lane(tr: &mut soundcraft_model::Track, lane: &soundcraft_model::AutomationLane, base: f32, r: soundcraft_time::Range) {
    // Clearing the lane is only safe when no audio plays outside the selection; otherwise the
    // held edge values outside would fall back to the fader level.
    let clips_inside = tr.clips().iter().all(|c| c.start >= r.start && c.end() <= r.end);
    let covers_all = clips_inside && lane.points.iter().all(|pt| pt.at >= r.start && pt.at < r.end);
    let lane_m = tr.lane_mut(&AutoParam::Volume);
    if covers_all {
        lane_m.clear_range(r.start, r.end);
    } else {
        // Hold the fader across the selection and anchor the samples on either side, so the
        // curve outside does not interpolate through the gap or keep the old level inside.
        let before = (r.start > 0).then(|| lane.value_at(r.start - 1, base));
        let after = lane.value_at(r.end, base);
        lane_m.clear_range(r.start, r.end);
        if let Some(v) = before {
            lane_m.set_point(r.start - 1, v);
        }
        lane_m.set_point(r.start, base);
        if r.end - 1 > r.start {
            lane_m.set_point(r.end - 1, base);
        }
        lane_m.set_point(r.end, after);
    }
}

fn vol_to_clip_gain(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "automation.volume_to_clip_gain", p)?;
    let r = range_param(e, "automation.volume_to_clip_gain", p)?;
    let s = e.session_mut();
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        let Some(lane) = tr.lane(&AutoParam::Volume).cloned().filter(|l| !l.points.is_empty()) else { continue };
        let base = tr.mixer.volume_db;
        if let Some(pl) = tr.playlist_mut() {
            for c in pl.clips.iter_mut().filter(|c| c.range().overlaps(&r)) {
                bake_volume_into_clip(c, &lane, base, r);
            }
        }
        reset_volume_lane(tr, &lane, base, r);
    }
    Ok(json!({}))
}

fn clip_gain_to_vol(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "automation.clip_gain_to_volume", p)?;
    let r = range_param(e, "automation.clip_gain_to_volume", p)?;
    let s = e.session_mut();
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        let base = tr.mixer.volume_db;
        // An existing lane overrides the fader, so the clip gain rides on top of the lane value.
        let old = tr.lane(&AutoParam::Volume).cloned();
        let level = |at: i64| old.as_ref().map_or(base, |l| l.value_at(at, base));
        let mut pins = Vec::new();
        let mut pts = Vec::new();
        if let Some(pl) = tr.playlist_mut() {
            for c in pl.clips.iter_mut().filter(|c| c.range().overlaps(&r)) {
                // Pin the unchanged level just outside the clip so the neighbouring segments keep their shape.
                if c.start > 0 {
                    pins.push((c.start - 1, level(c.start - 1)));
                }
                pins.push((c.end(), level(c.end())));
                // The clip edges always get a point, so the envelope's first and last values hold out to them.
                let mut ats = vec![c.start, c.end() - 1];
                ats.extend(c.gain_env.iter().map(|&(o, _)| c.start + o).filter(|&at| at > c.start && at < c.end() - 1));
                // The lane's own points inside the clip carry the clip gain too.
                if let Some(l) = &old {
                    ats.extend(l.points.iter().map(|pt| pt.at).filter(|&at| at > c.start && at < c.end() - 1));
                }
                let env = EnvLookup::new(&c.gain_env);
                for at in ats {
                    pts.push((at, level(at) + c.gain_db + env.db(at - c.start)));
                }
                c.gain_db = 0.0;
                c.gain_env.clear();
            }
        }
        let lane = tr.lane_mut(&AutoParam::Volume);
        // Pins first, so a neighbouring clip's converted points win where they meet.
        for (at, v) in pins.into_iter().chain(pts) {
            lane.set_point(at, v);
        }
    }
    Ok(json!({}))
}

fn send_copy_slots(p: &Value, id: &str) -> Result<Vec<usize>> {
    let sends = p
        .get("sends")
        .and_then(Value::as_array)
        .filter(|sends| !sends.is_empty())
        .ok_or_else(|| bad(id, "`sends` must list one or more send slots"))?;
    let mut slots = Vec::new();
    for send in sends {
        let slot = slot_value(send, SEND_SLOTS).ok_or_else(|| bad(id, format!("invalid send slot {send}")))?;
        if !slots.contains(&slot) {
            slots.push(slot);
        }
    }
    Ok(slots)
}

fn send_copy_parameters(p: &Value, id: &str, default: Vec<AutoParam>) -> Result<Vec<AutoParam>> {
    let Some(parameters) = p.get("parameters") else { return Ok(default) };
    let parameters =
        parameters.as_array().filter(|p| !p.is_empty()).ok_or_else(|| bad(id, "`parameters` must list one or more of volume, pan, and mute"))?;
    let mut result = Vec::new();
    for parameter in parameters {
        let param = match parameter.as_str() {
            Some("volume") => AutoParam::Volume,
            Some("pan") => AutoParam::Pan(0),
            Some("mute") => AutoParam::Mute,
            _ => return Err(bad(id, format!("unsupported main mix parameter {parameter}"))),
        };
        if !result.contains(&param) {
            result.push(param);
        }
    }
    Ok(result)
}

fn send_target_format(s: &Session, track: &soundcraft_model::Track, slot: usize, id: &str) -> Result<soundcraft_model::ChannelFormat> {
    let label = || format!("send {} on {}", char::from(b'A' + slot as u8), track.name);
    let send = track.mixer.sends.get(slot).and_then(Option::as_ref).ok_or_else(|| bad(id, format!("{} is empty", label())))?;
    if let soundcraft_model::Route::Bus(bus) = send.target
        && let Some(bus) = s.bus(bus)
    {
        return Ok(bus.format);
    }
    Err(bad(id, format!("{} must target an existing bus", label())))
}

fn validate_send_pan_width(track: &soundcraft_model::Track, format: soundcraft_model::ChannelFormat, id: &str) -> Result<()> {
    if !soundcraft_model::send_pan_width_compatible(track, format) {
        return Err(bad(id, "copying pan requires a mono track sending to a stereo bus"));
    }
    Ok(())
}

fn copy_current_to_sends(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.copy_current_to_sends";
    let tracks = tracks_required(e, id, p)?;
    let slots = send_copy_slots(p, id)?;
    let parameters = send_copy_parameters(p, id, vec![AutoParam::Volume, AutoParam::Mute])?;
    let s = e.session();
    let at = position_param(e, id, p, "at")?.unwrap_or(if e.transport.playing { e.transport.position } else { s.edit.selection.start });
    let mut values = Vec::new();
    for track in tracks {
        let track = s.track(track).ok_or_else(|| bad(id, "no track"))?;
        for &slot in &slots {
            let format = send_target_format(s, track, slot, id)?;
            if parameters.contains(&AutoParam::Pan(0)) {
                validate_send_pan_width(track, format, id)?;
            }
        }
        let current: Vec<_> = parameters.iter().map(|param| (param, automation_value_at(s, track, param, at))).collect();
        values.push((track.id, current));
    }

    let s = e.session_mut();
    for (track, current) in values {
        let Some(track) = s.track_mut(track) else { continue };
        for &slot in &slots {
            let Some(send) = track.mixer.sends.get_mut(slot).and_then(Option::as_mut) else { continue };
            for &(param, value) in &current {
                match param {
                    AutoParam::Volume => send.level_db = value.clamp(-144.0, 12.0),
                    AutoParam::Pan(0) => send.pan = value.clamp(-1.0, 1.0),
                    AutoParam::Mute => send.mute = value >= 0.5,
                    _ => {}
                }
            }
        }
    }
    Ok(json!({"sends": slots}))
}

fn copy_to_send(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "automation.copy_to_send";
    let tracks = tracks_required(e, id, p)?;
    if p.get("sends").is_some() {
        if p.get("send").is_some_and(|send| !send.is_null()) {
            return Err(bad(id, "pass send or sends, but not both"));
        }
        return copy_send_envelopes(e, p, &tracks, &send_copy_slots(p, id)?);
    }
    // No `send` means Send A (the menu item passes none); a given one must be valid.
    let slot = match p.get("send") {
        None | Some(Value::Null) => 0,
        Some(_) => slot_of(p, "send", SEND_SLOTS).ok_or_else(|| {
            bad("automation.copy_to_send", format!("`send` must be 0..{} or a..{}", SEND_SLOTS - 1, (b'a' + SEND_SLOTS as u8 - 1) as char))
        })?,
    } as u8;
    if p.get("parameters").is_some() {
        return copy_send_envelopes(e, p, &tracks, &[usize::from(slot)]);
    }
    // Keep the original volume-only insertion and fallback for existing callers.
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            let pts = tr.lane(&AutoParam::Volume).map(|l| l.points.clone()).unwrap_or_default();
            let v = tr.mixer.volume_db;
            let lane = tr.lane_mut(&AutoParam::SendLevel(slot));
            if pts.is_empty() {
                lane.set_point(0, v);
            }
            for pt in pts {
                lane.set_point(pt.at, pt.value);
            }
        }
    }
    Ok(json!({}))
}

fn copy_send_envelopes(e: &mut Engine, p: &Value, tracks: &[TrackId], slots: &[usize]) -> Result<Value> {
    let id = "automation.copy_to_send";
    let parameters = send_copy_parameters(p, id, vec![AutoParam::Volume])?;
    let s = e.session();
    let mut copies = Vec::new();
    for track in tracks {
        let track = s.track(*track).ok_or_else(|| bad(id, "no track"))?;
        for &slot in slots {
            let format = send_target_format(s, track, slot, id)?;
            if parameters.contains(&AutoParam::Pan(0)) {
                validate_send_pan_width(track, format, id)?;
            }
            if parameters.contains(&AutoParam::Mute) && (track.format.is_ambisonic() || format.is_ambisonic()) {
                return Err(bad(id, "send mute automation requires a non-ambisonic track and bus"));
            }
        }
        for param in &parameters {
            let lane = track
                .lane(param)
                .filter(|lane| !lane.points.is_empty())
                .ok_or_else(|| bad(id, format!("{} has no {} automation", track.name, param.label())))?;
            copies.push((track.id, lane.clone()));
        }
    }
    let s = e.session_mut();
    for (track, source) in copies {
        let Some(track) = s.track_mut(track) else { continue };
        for &slot in slots {
            let slot = slot as u8;
            let param = match source.param {
                AutoParam::Volume => AutoParam::SendLevel(slot),
                AutoParam::Pan(0) => AutoParam::SendPan(slot),
                AutoParam::Mute => AutoParam::SendMute(slot),
                _ => continue,
            };
            track.lane_mut(&param).points.clone_from(&source.points);
        }
    }
    Ok(json!({"sends": slots}))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod meter_command_tests {
    use super::*;

    #[test]
    fn gain_reduction_rule_is_stored_and_validated() {
        let mut engine = Engine::default();
        assert_eq!(engine.execute("mix.gr_meter_rule", &json!({})).unwrap()["rule"], "compressor");
        assert_eq!(engine.execute("mix.gr_meter_rule", &json!({"rule":"combined"})).unwrap()["rule"], "combined");
        assert_eq!(engine.execute("mix.gr_meter_rule", &json!({})).unwrap()["rule"], "combined");
        assert!(engine.execute("mix.gr_meter_rule", &json!({"rule":"average"})).is_err());
    }

    #[test]
    fn linked_monitor_levels_follow_each_other_until_unlinked() {
        let mut engine = Engine::default();
        let track = engine.execute("track.new", &json!({"name":"Voice"})).unwrap()["tracks"][0].as_u64().unwrap();
        let report = engine.execute("mix.monitor_level", &json!({"tracks":[track],"playback_db":-3.0,"record_db":-9.0,"linked":true})).unwrap();
        assert_eq!(
            (report["tracks"][0]["playback_db"].as_f64(), report["tracks"][0]["record_db"].as_f64()),
            (Some(-3.0), Some(-3.0)),
            "enabling the link copies playback to record"
        );
        let report = engine.execute("mix.monitor_level", &json!({"tracks":[track],"record_db":-12.0})).unwrap();
        assert_eq!(
            (report["tracks"][0]["playback_db"].as_f64(), report["tracks"][0]["record_db"].as_f64()),
            (Some(-12.0), Some(-12.0)),
            "a linked change follows on both sides"
        );
        let report = engine.execute("mix.monitor_level", &json!({"tracks":[track],"record_db":-18.0,"linked":false})).unwrap();
        assert_eq!(
            (report["tracks"][0]["playback_db"].as_f64(), report["tracks"][0]["record_db"].as_f64()),
            (Some(-12.0), Some(-18.0)),
            "unlinked levels diverge"
        );
        assert!(engine.execute("mix.monitor_level", &json!({"tracks":[track],"playback_db":20.0})).is_err());
    }

    #[test]
    fn trackpunch_eligibility_is_separate_from_arming() {
        let mut e = Engine::default();
        let a = e.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("A"));
        let b = e.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("B"));
        e.execute("mix.record_arm", &json!({"track": a})).unwrap();
        assert_eq!(e.execute("mix.trackpunch_eligible", &json!({"track": a})).unwrap()["tracks"][0]["eligible"].as_bool(), Some(false));
        let report = e.execute("mix.trackpunch_eligible", &json!({"tracks": [a, b], "value": true})).unwrap();
        let tracks = report["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0]["eligible"].as_bool(), Some(true));
        assert_eq!(tracks[0]["armed"].as_bool(), Some(true));
        assert_eq!(tracks[1]["eligible"].as_bool(), Some(true));
        assert_eq!(tracks[1]["armed"].as_bool(), Some(false), "eligibility does not arm the track");
        assert!(!e.session().track(b).unwrap().mixer.record_arm);
    }

    #[test]
    fn meter_source_selects_a_named_bus_and_clears() {
        let mut engine = Engine::default();
        engine.execute("setup.io", &json!({"action":"create_bus","name":"Meter bus","format":"stereo"})).unwrap();
        assert_eq!(engine.execute("mix.meter_source", &json!({"path":"Meter bus"})).unwrap()["path"], "Meter bus");
        assert_eq!(engine.execute("mix.meter_source", &json!({})).unwrap()["path"], "Meter bus");
        assert!(engine.execute("mix.meter_source", &json!({"path":"Missing"})).is_err());
        assert_eq!(engine.execute("mix.meter_source", &json!({"path":null})).unwrap()["path"], serde_json::Value::Null);
        assert_eq!(engine.execute("mix.meter_source", &json!({})).unwrap()["path"], serde_json::Value::Null);
    }
}

#[cfg(test)]
mod io_bus_command_tests {
    use super::*;

    #[test]
    fn output_with_matching_bus_is_one_undo_and_keeps_unrelated_state() {
        let mut engine = Engine::default();
        engine.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"stereo"})).unwrap();
        let kick = engine.execute("track.new", &json!({"name":"Kick"})).unwrap()["tracks"][0].as_u64().unwrap();
        engine.execute("track.output", &json!({"tracks":[kick],"output":"Out 1-2","create_bus":false})).unwrap();
        let before = engine.session().outputs.clone();
        let created = engine.execute("setup.io_output_with_bus", &json!({"name":"Cue","format":"mono"})).unwrap();
        assert!(engine.session().bus_by_name("Cue").is_some(), "the matching bus is created");
        assert_eq!(created["bus"]["name"], "Cue");
        let cue = engine.session().bus_by_name("Cue").unwrap();
        let path = engine.session().outputs.iter().find(|path| path.name == "Cue").unwrap();
        assert_eq!(created["bus"]["id"].as_u64(), Some(cue.id.0));
        assert_eq!(path.format, cue.format, "the output path and its bus share one width");
        assert!(engine.undo(), "the output and matching bus share one undo step");
        assert_eq!(engine.session().outputs, before, "unrelated output paths survive");
        assert!(engine.session().bus_by_name("Cue").is_none(), "undo removes the matching bus");
        assert!(engine.session().bus_by_name("Verb").is_some(), "unrelated busses survive");
        assert_eq!(
            engine.session().track(soundcraft_model::TrackId(kick)).unwrap().mixer.output,
            soundcraft_model::Route::Main,
            "unrelated routes survive"
        );
    }
}
