//! Track menu commands.
use super::playlist_groups;
use super::{
    CommandSpec, always, bad, bool_or, has_selection, has_tracks, i64_or, range_param, str_param, track_param, tracks_param, tracks_required,
};

pub(super) use crate::edit::in_folder;
use crate::{Engine, Result, cmd, group_keys::GroupKey, group_links};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, ClipContent, Group, GroupId, Playlist, Route, Session, Track, TrackHeight, TrackId, TrackKind, TrackPitch};
use std::collections::{HashMap, HashSet};

mod duplicate_vca;
pub(super) mod elastic;
mod width;

/// Returns the track command specifications exposed to UI and automation clients.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "track.select_headers", "Select Track Headers", [], None, "{tracks?: [id|name]}", always, select_headers),
        cmd!(
            "track.new",
            "New...",
            ["Track"],
            Some("Cmd+Shift+N"),
            "{count?: 1, format?: mono|stereo|5.1…, kind?: audio|aux|master|midi|instrument|vca|folder, name?, timebase?: samples|ticks, elastic?: none|polyphonic|rhythmic|monophonic|varispeed|x-form (audio only), instrument?: plugin id, rows?: [objects with the same fields] (1–128 tracks total)}",
            always,
            new_track
        ),
        cmd!(
            "track.new_from_last",
            "Create Track with Last Settings",
            ["Track"],
            None,
            "{audio?: false} — create one track with the last track creation settings; `audio` changes only the kind",
            always,
            new_from_last
        ),
        cmd!(
            "track.group",
            "Group...",
            ["Track"],
            Some("Cmd+G"),
            "{name?, tracks?, key?: a|2a|…, edit?: true, mix?: true, playlists?: false, follow_shared?: bool, mix_controls?: [volume|mute|solo|record|pan], send_levels?: [slot], insert_params?: [slot]}",
            has_selection,
            group
        ),
        cmd!("track.group_duplicate", "Duplicate Group", [], None, "{group: id|name|key}", always, duplicate_group),
        cmd!("track.group_show_only", "Show Only Group Tracks", [], None, "{group: id|name|key}", always, show_only_group),
        cmd!(
            "track.group_pin",
            "Pin Group Tracks",
            [],
            None,
            "{group: id|name|key, value?: bool} — pins all members (or unpins if all are pinned)",
            always,
            pin_group
        ),
        cmd!("track.ungroup", "Delete Group", [], None, "{group: id|name|key}", always, delete_group),
        cmd!("track.delete_active_groups", "Delete Active Groups", [], None, "{}", always, delete_active_groups),
        cmd!("track.group_toggle", "Toggle Group Active", [], None, "{group: id|name|key}", always, toggle_group),
        cmd!("track.group_all", "Link Same-Type Tracks", [], None, "{active?: bool — toggle by default}", always, toggle_all_group),
        cmd!("track.group_suspend", "Suspend Groups", [], None, "{suspended?: bool — toggle by default}", always, suspend_groups),
        cmd!(
            "track.group_prioritize",
            "Make Highest Priority",
            [],
            None,
            "{group: id|name|key} — move the group above other groups",
            always,
            prioritize_group
        ),
        cmd!(
            "track.group_shared_links",
            "Shared Group Link Settings",
            [],
            None,
            "{mix_controls?: [volume|mute|solo|record|pan], send_levels?: [slot], insert_params?: [slot]} — query or set the session-wide mix group links",
            always,
            shared_group_links
        ),
        cmd!(
            "track.group_modify",
            "Modify Group",
            [],
            None,
            "{group: id|name|key, name?, tracks?, key?: a|2a|…, edit?, mix?, playlists?, follow_shared?: bool, mix_controls?: [volume|mute|solo|record|pan], send_levels?: [slot], insert_params?: [slot]}",
            always,
            modify_group
        ),
        cmd!(
            "track.duplicate",
            "Duplicate...",
            ["Track"],
            Some("Alt+Shift+D"),
            "{tracks?, count?: 1 (copies per track, 1–128), playlists?: true (legacy clip-copy default), active_playlist?: bool, alternate_playlists?: bool, automation?: true, inserts?: true, sends?: true, independent_vca?: false (fold the VCA level and mute into the duplicate)}",
            has_selection,
            duplicate
        ),
        cmd!("track.split_into_mono", "Split into Mono", ["Track"], None, "{tracks?}", has_selection, split_mono),
        cmd!("track.make_inactive", "Make Inactive", ["Track"], None, "{tracks?, inactive?: bool}", has_selection, |e, p| flag(
            e,
            p,
            "track.make_inactive",
            |t, v| t.inactive = v,
            |t| t.inactive
        )),
        cmd!("track.move_to_new_folder", "Move to New Folder...", ["Track"], Some("Cmd+Alt+Shift+N"), "{tracks?, name?}", has_selection, |e, p| {
            move_to_folder(e, p, true)
        }),
        cmd!(
            "track.move_to_new_basic_folder",
            "Move to New Basic Folder",
            ["Track"],
            None,
            "{tracks?, name?}",
            has_selection,
            |e, p| move_to_folder(e, p, false)
        ),
        cmd!("track.move_to_folder", "Move to Folder", [], None, "{tracks?, folder}", has_selection, move_into_folder),
        cmd!("track.remove_from_folder", "Remove from Folder", [], None, "{tracks?}", has_selection, remove_from_folder),
        cmd!(
            noundo "track.select_siblings",
            "Select Sibling Tracks",
            ["Track"],
            None,
            "{track?: id|name} — select all direct members of the track's parent folder; defaults to the first selected folder member",
            |e| sibling_anchor(e).map(|_| ()).ok_or_else(|| "select a track inside a folder".into()),
            select_siblings
        ),
        cmd!(
            "track.change_width",
            "Change Track Width",
            ["Track", "Change Track Width"],
            None,
            "{tracks?, format: mono|stereo|…} — validates clips, audio paths and hosted plug-ins before changing any track",
            has_selection,
            width::change_width
        ),
        cmd!("track.delete", "Delete", ["Track"], None, "{tracks?, include_members?: false, preserve_playlists?: false}", has_selection, delete),
        cmd!(
            "track.delete_keep_playlists",
            "Delete and Keep Playlists",
            ["Track"],
            None,
            "{tracks?, include_members?: false}",
            has_selection,
            |e, p| delete_impl(e, p, true)
        ),
        cmd!(query "track.retained_playlists", "List Retained Track Playlists", [], None, "{}", always, retained_playlists),
        cmd!(
            "track.reassign_playlist",
            "Reassign Retained Playlist",
            ["Track"],
            None,
            "{from, to, playlist?: index (defaults to the retained track's active playlist), remove_source?: true}",
            always,
            reassign_playlist
        ),
        cmd!("track.rename", "Rename Track", [], None, "{track, name}", has_tracks, rename),
        cmd!(
            "track.rename_batch",
            "Batch Rename...",
            [],
            Some("Alt+Shift+R"),
            "{tracks?, base?: string (empty keeps each track name), start?: 1, digits?: 2} — rename in session track order",
            has_selection,
            rename_batch
        ),
        cmd!(
            "track.unpitched",
            "Set Track Unpitched",
            [],
            None,
            "{track? | tracks?, unpitched: bool} — excludes MIDI or Instrument tracks from key-change pitch edits",
            has_tracks,
            unpitched
        ),
        cmd!("track.comments", "Track Comments", [], None, "{track, comments}", has_tracks, comments),
        cmd!("track.color", "Track Color", [], None, "{tracks?, color: [r,g,b] | palette index}", has_selection, color),
        cmd!(
            "track.height",
            "Track Height",
            [],
            None,
            "{tracks?, height: micro|mini|small|medium|large|jumbo|extreme | points}",
            has_selection,
            height
        ),
        cmd!("track.height_up", "Increase Track Height", [], Some("Ctrl+Up"), "{tracks?} — one preset taller", has_selection, |e, p| height_step(
            e, p, true
        )),
        cmd!("track.height_down", "Decrease Track Height", [], Some("Ctrl+Down"), "{tracks?} — one preset shorter", has_selection, |e, p| {
            height_step(e, p, false)
        }),
        cmd!(
            "track.view",
            "Track View",
            [],
            None,
            "{tracks?, view: waveform|blocks|notes|volume|pan|mute|volume_composite|<automation id>}",
            has_selection,
            view
        ),
        cmd!("track.hide", "Hide Track", [], None, "{tracks?, hidden?: bool}", has_selection, |e, p| flag(
            e,
            p,
            "track.hide",
            |t, v| t.hidden = v,
            |t| t.hidden
        )),
        cmd!(
            "track.show_in_selection",
            "Show Tracks with Clips in Selection",
            [],
            None,
            "{} — show tracks whose active clips overlap the timeline selection",
            |e| if visibility_selection(e.session()).is_empty() { Err("make a timeline selection first".into()) } else { Ok(()) },
            show_in_selection
        ),
        cmd!("track.pin", "Pin Track", [], None, "{tracks?, value?: bool}", has_selection, |e, p| flag(
            e,
            p,
            "track.pin",
            |t, v| t.pinned = v,
            |t| t.pinned
        )),
        cmd!(
            noundo "view.layout_options",
            "Layout and Navigation Options",
            [],
            None,
            "{pinned_height?: original|micro|mini|small|medium|large|jumbo|extreme, track_color_rule?: order|type, clip_color_rule?: track|source, wheel_snap?: bool, fast_nav_latch?: bool, fast_nav_speed?: 100..=800 percent} (omitted: read current)",
            always,
            layout_options
        ),
        cmd!("track.move", "Move Track", [], None, "{track, to: index}", has_tracks, move_track),
        cmd!("track.sort", "Sort Tracks", [], None, "{by: name|type} — sort tracks within each folder", has_tracks, sort_tracks),
        cmd!(
            "track.freeze",
            "Freeze",
            ["Track"],
            None,
            "{tracks?, value?: bool, through_slot?: index} — cache through a zero-based insert slot or restore the live chain",
            has_selection,
            freeze
        ),
        cmd!("track.freeze_all", "Freeze Tracks by Type", [], None, "{types?: [audio|aux|instrument], value?: bool}", super::always, freeze_all),
        cmd!(query "track.freeze_status", "Frozen Tracks", [], None, "{}", super::always, |e, _| {
            let tracks: Vec<_> = frozen_track_ids(e.session()).collect();
            Ok(json!({"count": tracks.len(), "tracks": tracks}))
        }),
        cmd!(
            "track.commit",
            "Commit...",
            ["Track"],
            Some("Alt+Shift+C"),
            "{tracks?, selection?: bool, start?, end?, length?, preserve_clips?: bool, merge_tails?: bool, through_slot?: zero-based index, source_action?: keep|inactive|hide_inactive, placement?: adjacent|grouped, mix_automation?: editable|bake, copy_sends?: bool, copy_groups?: bool, include_plugin_returns?: bool, bit_depth?: 16|24|32f}",
            has_selection,
            commit
        ),
        cmd!(noundo "track.bounce", "Bounce...", ["Track"], Some("Cmd+Alt+Shift+B"), "{path, track?, start?, end?, length?, bit_depth?: 16|24|32f, include_mix_controls?: bool, replace?: bool}", |e| {
            if e.header_tracks().len() == 1 { Ok(()) } else { Err("select one track to bounce".into()) }
        }, super::track_bounce::run),
        cmd!("track.bypass_inserts", "All", ["Track", "Bypass Inserts"], Some("Shift+A"), "{tracks?, bypass?: bool}", has_selection, bypass_inserts),
        cmd!(
            "track.mute_sends",
            "All",
            ["Track", "Mute Sends"],
            Some("Shift+Q"),
            "{tracks?, mute?: bool} (toggles when omitted)",
            has_selection,
            |e, p| super::track_more::mute_sends_where(e, p, 0, 10)
        ),
        cmd!(noundo "track.set_record_to_input_only", "Set Record Tracks to Input Only", ["Track"], Some("Alt+K"), "{}", always, |e, _| {
            let s = e.runtime_session_mut();
            let mut n = 0;
            for t in &mut s.tracks {
                if t.mixer.record_arm {
                    t.mixer.input_monitor = true;
                    n += 1;
                }
            }
            Ok(json!({"tracks": n}))
        }),
        cmd!(noundo "track.scroll_to", "Scroll to Track...", ["Track"], Some("Cmd+Alt+F"), "{track}", has_tracks, |e, p| {
            let t = track_param(e, "track.scroll_to", p, "track")?.ok_or_else(|| bad("track.scroll_to", "`track` required"))?;
            let s = e.session_mut();
            soundcraft_model::header_selection::set(&mut s.edit, &[t]);
            Ok(json!({"track": t}))
        }),
        cmd!("track.clear_clip_indicators", "Clear All Clip Indicators", ["Track"], Some("Alt+C"), "{}", always, |_, _| Ok(json!({"cleared": true}))),
        cmd!("track.clear_trim_automation", "Clear Trim Automation", ["Track"], None, "{tracks?}", has_selection, super::track_more::clear_trim),
        cmd!("track.create_click", "Create Click Track", ["Track"], None, "{}", always, create_click),
        cmd!("track.playlist_new", "New Playlist", [], None, "{track?, name?, at_top?: false}", has_selection, |e, p| new_playlist(e, p, false)),
        cmd!("track.playlist_duplicate", "Duplicate Playlist", [], None, "{track?, name?, at_top?: false}", has_selection, |e, p| new_playlist(
            e, p, true
        )),
        cmd!(
            "track.playlist_select",
            "Select Playlist",
            [],
            None,
            "{track?, index | name} — active playlist-linked group members also select the corresponding index when available",
            has_selection,
            select_playlist
        ),
        cmd!("track.playlist_delete_unused", "Delete Unused Playlists", [], None, "{track?}", has_selection, |e, p| {
            let tracks = tracks_required(e, "track.playlist_delete_unused", p)?;
            let s = e.session_mut();
            let mut n = 0;
            for t in tracks {
                if let Some(tr) = s.track_mut(t)
                    && let Some(active) = tr.playlists.get(tr.active_playlist).cloned()
                {
                    n += tr.playlists.len() - 1;
                    let previous = tr.active_playlist;
                    tr.playlists = vec![active];
                    tr.active_playlist = 0;
                    soundcraft_model::playlist_lane::reindex(&mut s.edit, t, |index| (index == previous).then_some(0));
                }
            }
            Ok(json!({"deleted": n}))
        }),
        cmd!(
            noundo "track.folder_toggle",
            "Open/Close Folder",
            [],
            None,
            "{track, open?: bool, scope?: single|siblings|recursive} (recursive includes this folder and its descendants)",
            has_tracks,
            folder_toggle
        ),
        cmd!(
            "track.vca",
            "Assign to VCA",
            [],
            None,
            "{tracks?, vca: VCA track id|name | null, preserve_automation?: false (coalesce level and mute when detaching)}",
            has_selection,
            assign_vca
        ),
        cmd!(
            "track.playlist_promote",
            "Promote to Main Playlist",
            [],
            None,
            "{track, playlist: index, start?, end?} (copy that range from an alternate playlist into the active one)",
            has_tracks,
            |e, p| {
                let t = track_param(e, "track.playlist_promote", p, "track")?.ok_or_else(|| bad("track.playlist_promote", "`track` required"))?;
                let idx =
                    p.get("playlist").and_then(Value::as_u64).ok_or_else(|| bad("track.playlist_promote", "`playlist` index required"))? as usize;
                let r = range_param(e, "track.playlist_promote", p)?;
                if r.is_empty() {
                    return Err(bad("track.playlist_promote", "give `start` and `end`"));
                }
                let s = e.session_mut();
                let (src, active) = {
                    let tr = s.track(t).ok_or_else(|| bad("track.playlist_promote", "no track"))?;
                    (tr.playlists.get(idx).cloned().ok_or_else(|| bad("track.playlist_promote", "no such playlist"))?, tr.active_playlist)
                };
                if idx == active {
                    return Err(bad("track.playlist_promote", "that playlist is already active"));
                }
                // Copy the clips of the source playlist inside the range (via a temporary active switch).
                if let Some(tr) = s.track_mut(t) {
                    tr.active_playlist = idx;
                }
                let clips = crate::edit::copy_range(s, t, r);
                if let Some(tr) = s.track_mut(t) {
                    tr.active_playlist = active;
                }
                let _ = src;
                let ids = crate::edit::paste(s, t, r.start, &clips, r.len(), false).unwrap_or_default();
                Ok(json!({"clips": ids}))
            }
        ),
        cmd!(
            "track.input",
            "Track Input",
            [],
            None,
            "{tracks?, input: none|bus name|hardware name|MIDI:<channel 1-16 or *>:<device or *> (MIDI and instrument tracks), hardware?: bool}",
            has_selection,
            |e, p| route(e, p, true)
        ),
        cmd!("track.output", "Track Output", [], None, "{tracks?, output: main|none|bus name}", has_selection, |e, p| route(e, p, false)),
        cmd!(
            "track.output_assignments",
            "Direct Output Assignments",
            [],
            None,
            "{tracks?, outputs: [main|bus name|bus ID]} — outputs are assigned directly, independently of sends",
            has_tracks,
            output_assignments
        ),
        cmd!(
            "track.input_active",
            "Set Track Input Assignment Active",
            [],
            None,
            "{track?, active?: bool} (omitted: toggle)",
            has_selection,
            |e, p| assignment_active(e, p, true)
        ),
        cmd!(
            "track.output_active",
            "Set Track Output Assignment Active",
            [],
            None,
            "{track?, active?: bool} (omitted: toggle)",
            has_selection,
            |e, p| assignment_active(e, p, false)
        ),
        cmd!("track.timebase", "Track Timebase", [], None, "{tracks?, ticks: bool}", has_selection, |e, p| flag(
            e,
            p,
            "track.timebase",
            |t, v| t.ticks_timebase = v,
            |t| t.ticks_timebase
        )),
        cmd!(
            "track.elastic_render_mode",
            "Elastic Processing Mode",
            [],
            None,
            "{tracks?, mode: realtime|rendered}",
            has_selection,
            super::clip_warp::live::set
        ),
        cmd!(
            "track.elastic",
            "Elastic Audio",
            [],
            None,
            "{tracks?, algorithm?: polyphonic|rhythmic|monophonic|varispeed|x-form|none, on_disable?: keep|revert}",
            has_selection,
            elastic::set
        ),
    ]
}

/// The pinned-lane height policies; index 0 keeps each track's own height.
const PINNED_HEIGHT_POLICIES: [&str; 8] = ["original", "micro", "mini", "small", "medium", "large", "jumbo", "extreme"];
const PINNED_HEIGHT_KEY: &str = "view.pinned_track_height";
const TRACK_COLOR_BY_TYPE: &str = "view.track_color_rule.type";
const CLIP_COLOR_BY_SOURCE: &str = "view.clip_color_rule.source";
const WHEEL_SNAP_TO_TRACK: &str = "view.wheel_scroll_snaps_to_track";
const FAST_NAV_LATCH: &str = "transport.fast_navigation_latched";
const FAST_NAV_SPEED: &str = "transport.fast_navigation_percent";

/// A stable automatic colour per track kind, used by the `type` colour rule.
fn track_type_color(kind: TrackKind) -> [u8; 3] {
    match kind {
        TrackKind::Audio => [70, 120, 200],
        TrackKind::Aux => [200, 150, 80],
        TrackKind::Master => [140, 140, 140],
        TrackKind::Midi => [90, 180, 110],
        TrackKind::Instrument => [160, 110, 200],
        TrackKind::Vca => [180, 180, 180],
        TrackKind::Folder => [120, 160, 160],
        TrackKind::Video => [150, 120, 120],
    }
}

/// Edit-window layout and fast-navigation preferences, saved with the session.
fn layout_options(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "view.layout_options";
    let s = e.session_mut();
    if let Some(value) = str_param(p, "pinned_height") {
        let index = PINNED_HEIGHT_POLICIES
            .iter()
            .position(|policy| policy.eq_ignore_ascii_case(value))
            .ok_or_else(|| bad(ID, "`pinned_height` must be original, micro, mini, small, medium, large, jumbo or extreme"))?;
        s.edit.values.insert(PINNED_HEIGHT_KEY.into(), index as f64);
    }
    if let Some(value) = p.get("track_color_rule") {
        let rule = value.as_str().ok_or_else(|| bad(ID, "`track_color_rule` must be order or type"))?;
        if !matches!(rule, "order" | "type") {
            return Err(bad(ID, "`track_color_rule` must be order or type"));
        }
        s.edit.set_flag(TRACK_COLOR_BY_TYPE, rule == "type");
    }
    if let Some(value) = p.get("clip_color_rule") {
        let rule = value.as_str().ok_or_else(|| bad(ID, "`clip_color_rule` must be track or source"))?;
        if !matches!(rule, "track" | "source") {
            return Err(bad(ID, "`clip_color_rule` must be track or source"));
        }
        s.edit.set_flag(CLIP_COLOR_BY_SOURCE, rule == "source");
    }
    for (key, param) in [(WHEEL_SNAP_TO_TRACK, "wheel_snap"), (FAST_NAV_LATCH, "fast_nav_latch")] {
        if let Some(value) = p.get(param) {
            let on = value.as_bool().ok_or_else(|| bad(ID, format!("`{param}` must be true or false")))?;
            s.edit.set_flag(key, on);
        }
    }
    if let Some(value) = p.get("fast_nav_speed") {
        let speed = value.as_f64().ok_or_else(|| bad(ID, "`fast_nav_speed` must be a percentage"))?;
        if !(100.0..=800.0).contains(&speed) {
            return Err(bad(ID, "`fast_nav_speed` must be from 100 to 800 percent"));
        }
        s.edit.values.insert(FAST_NAV_SPEED.into(), speed);
    }
    let pinned = PINNED_HEIGHT_POLICIES.get(s.edit.value(PINNED_HEIGHT_KEY, 0.0).round().clamp(0.0, 7.0) as usize).copied().unwrap_or("original");
    Ok(json!({
        "pinned_height": pinned,
        "track_color_rule": if s.edit.flag(TRACK_COLOR_BY_TYPE) { "type" } else { "order" },
        "clip_color_rule": if s.edit.flag(CLIP_COLOR_BY_SOURCE) { "source" } else { "track" },
        "wheel_snap": s.edit.flag(WHEEL_SNAP_TO_TRACK),
        "fast_nav_latch": s.edit.flag(FAST_NAV_LATCH),
        "fast_nav_speed": s.edit.value(FAST_NAV_SPEED, 300.0),
    }))
}

/// Creates either one legacy row or several validated rows as one command.
fn new_track(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = if let Some(rows) = p.get("rows") {
        let rows = rows.as_array().ok_or_else(|| bad("track.new", "`rows` must be an array"))?;
        if rows.is_empty() || rows.len() > 128 {
            return Err(bad("track.new", "`rows` must contain 1–128 rows"));
        }
        let mut total = 0_i64;
        for row in rows {
            if !row.is_object() || row.get("rows").is_some() {
                return Err(bad("track.new", "each row must be an object without nested rows"));
            }
            total = total.saturating_add(i64_or(row, "count", 1).clamp(1, 128));
        }
        if total > 128 {
            return Err(bad("track.new", "a single creation is limited to 128 tracks"));
        }
        let mut ids = Vec::new();
        for row in rows {
            ids.extend(new_track_row(e, row)?);
        }
        ids
    } else {
        new_track_row(e, p)?
    };
    soundcraft_model::header_selection::set(&mut e.session_mut().edit, &ids);
    let result = json!({"tracks": ids});
    e.last_track_settings = ids.last().and_then(|id| e.session().track(*id)).map(|t| (t.kind, t.format, t.ticks_timebase));
    Ok(result)
}

fn new_from_last(e: &mut Engine, p: &Value) -> Result<Value> {
    let (kind, format, ticks) = e.last_track_settings.unwrap_or((TrackKind::Audio, ChannelFormat::Mono, false));
    let kind = if bool_or(p, "audio", false) { TrackKind::Audio } else { kind };
    let timebase = if ticks { "ticks" } else { "samples" };
    let mut request = json!({"kind": kind.id(), "format": format.label(), "timebase": timebase});
    if let Some(algorithm) = p.get("elastic") {
        request["elastic"] = algorithm.clone();
    }
    new_track(e, &request)
}

/// All rows run inside one command, so failures roll back and Undo covers the whole creation.
fn new_track_row(e: &mut Engine, p: &Value) -> Result<Vec<TrackId>> {
    let count = i64_or(p, "count", 1).clamp(1, 128);
    let kind = match str_param(p, "kind") {
        Some(k) => TrackKind::from_id(k).ok_or_else(|| bad("track.new", format!("unknown kind `{k}`")))?,
        None => TrackKind::Audio,
    };
    let default_fmt = if matches!(kind, TrackKind::Master | TrackKind::Aux | TrackKind::Instrument | TrackKind::Folder) {
        ChannelFormat::Stereo
    } else {
        ChannelFormat::Mono
    };
    let format = match str_param(p, "format") {
        Some(f) => ChannelFormat::from_id(f).ok_or_else(|| bad("track.new", format!("unknown format `{f}`")))?,
        None => default_fmt,
    };
    let name = str_param(p, "name").map(str::to_string);
    let ticks = str_param(p, "timebase").map(|t| t == "ticks");
    // A missing instrument asks for the default; an explicit value must be a string plugin id,
    // even before a non-instrument row ignores it, so a number is not silently treated as absent.
    let instrument = match p.get("instrument") {
        None => None,
        Some(value) => {
            let id = value.as_str().ok_or_else(|| bad("track.new", "`instrument` must be a plugin id string"))?;
            if kind == TrackKind::Instrument {
                let info = super::clap::plugin_info(id).ok_or_else(|| bad("track.new", format!("unknown plugin `{id}`")))?;
                if !info.is_instrument {
                    return Err(bad("track.new", format!("`{id}` is not an instrument")));
                }
                Some(info.id.to_string())
            } else {
                None
            }
        }
    };
    let elastic = if let (TrackKind::Audio, Some(value)) = (kind, p.get("elastic")) {
        let algorithm = value
            .as_str()
            .filter(|id| crate::feature_names::ELASTIC_ALGORITHMS.contains(id))
            .ok_or_else(|| bad("track.new", "choose a supported Elastic Audio algorithm"))?;
        (algorithm != "none").then_some(algorithm)
    } else {
        None
    };
    let s = e.session_mut();
    let mut ids = Vec::new();
    for _ in 0..count {
        let id = s.add_track(kind, format, name.as_deref());
        if s.edit.flag(TRACK_COLOR_BY_TYPE)
            && let Some(track) = s.track_mut(id)
        {
            track.color = track_type_color(kind);
        }
        crate::no_input::assign_first_input(s, id);
        super::io_paths::apply_new_track_routing(s, id);
        if let Some(t) = s.track_mut(id) {
            if let Some(tb) = ticks {
                t.ticks_timebase = tb;
            }
            t.elastic = elastic.map(str::to_owned);
            if kind == TrackKind::Instrument {
                t.instrument = Some(soundcraft_model::Insert::new(instrument.clone().unwrap_or_else(|| "subtractive_synth".into())));
            }
        }
        if kind == TrackKind::Folder {
            let folder_name = s.track(id).map(|track| track.name.clone()).unwrap_or_else(|| "Folder".into());
            let bus_name = unique_folder_bus_name(s, &format!("{folder_name} Bus"), None);
            let bus = s.add_bus(&bus_name, format);
            if let Some(track) = s.track_mut(id) {
                track.mixer.input = Route::Bus(bus);
            }
        }
        ids.push(id);
    }
    Ok(ids)
}

fn group_slot_attrs(p: &Value, cmd: &str, key: &str, attrs: &[&str]) -> Result<Option<Vec<String>>> {
    p.get(key)
        .map(|value| {
            let slots = value.as_array().ok_or_else(|| bad(cmd, format!("`{key}` must be an array of slots")))?;
            let mut selected = vec![false; attrs.len()];
            for slot in slots {
                let index = super::mix::slot_value(slot, attrs.len()).ok_or_else(|| bad(cmd, format!("invalid slot {slot} in `{key}`")))?;
                selected[index] = true;
            }
            Ok(attrs.iter().zip(selected).filter(|(_, on)| *on).map(|(attr, _)| attr.to_string()).collect())
        })
        .transpose()
}

fn group_core_and_pan() -> impl Iterator<Item = &'static str> + Clone {
    soundcraft_model::CORE_MIX_GROUP_ATTRIBUTES.into_iter().chain([soundcraft_model::MIX_GROUP_PAN_ATTRIBUTE])
}

fn group_core_attrs(p: &Value, cmd: &str) -> Result<Option<Vec<String>>> {
    let Some(value) = p.get("mix_controls") else { return Ok(None) };
    let values = value.as_array().ok_or_else(|| bad(cmd, "`mix_controls` must be an array of control names"))?;
    let known = group_core_and_pan();
    for value in values {
        if !value.as_str().is_some_and(|name| known.clone().any(|attr| attr == name)) {
            return Err(bad(cmd, format!("invalid control {value} in `mix_controls`")));
        }
    }
    Ok(Some(known.filter(|name| values.iter().any(|value| value.as_str() == Some(*name))).map(str::to_owned).collect()))
}

fn group(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.group", p)?;
    let mut attributes = group_core_attrs(p, "track.group")?.unwrap_or_else(|| soundcraft_model::CORE_MIX_GROUP_ATTRIBUTES.map(str::to_owned).into());
    for (key, attrs) in [
        ("send_levels", soundcraft_model::SEND_LEVEL_GROUP_ATTRIBUTES.as_slice()),
        ("insert_params", soundcraft_model::INSERT_PARAM_GROUP_ATTRIBUTES.as_slice()),
    ] {
        attributes.extend(group_slot_attrs(p, "track.group", key, attrs)?.unwrap_or_default());
    }
    let playlists = group_playlist_link(p, "track.group")?.unwrap_or(false);
    let key = requested_group_key(e.session(), p, None, "track.group")?.unwrap_or_else(|| GroupKey::next(e.session()));
    let follow_shared = group_follow_shared(p, "track.group")?.unwrap_or(false);
    let s = e.session_mut();
    let id = GroupId(s.alloc());
    let name = str_param(p, "name").map_or_else(|| format!("Group {}", s.groups.len() + 1), str::to_string);
    let color = s.next_track_color();
    let mut group = Group {
        id,
        name,
        letter: 'a',
        members: tracks,
        edit: bool_or(p, "edit", true),
        mix: bool_or(p, "mix", true),
        active: true,
        color,
        attributes,
    };
    playlist_groups::set_link(&mut group, playlists);
    key.assign(&mut group);
    group_links::set_follows_shared(&mut group, follow_shared);
    s.groups.push(group);
    Ok(json!({"group": id, "key": key.to_string(), "follow_shared": follow_shared}))
}

fn requested_group_key(s: &Session, p: &Value, owner: Option<GroupId>, cmd: &str) -> Result<Option<GroupKey>> {
    let Some(value) = p.get("key") else { return Ok(None) };
    let key: GroupKey = value
        .as_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| bad(cmd, "`key` must be a letter or a bank number followed by a letter"))?;
    if !key.is_available(s, owner) {
        return Err(bad(cmd, format!("group key `{key}` is already in use")));
    }
    Ok(Some(key))
}

fn find_group(e: &Engine, p: &Value, cmd: &str) -> Result<GroupId> {
    let s = e.session();
    let g = match (p.get("group").and_then(Value::as_u64), str_param(p, "group")) {
        (Some(n), _) => s.groups.iter().find(|g| g.id.0 == n),
        (_, Some(name)) => {
            let key = name.parse::<GroupKey>().ok();
            let matches_key = |group: &Group| key == Some(GroupKey::of(group));
            key.filter(|key| !key.unbanked())
                .and_then(|_| s.groups.iter().find(|group| matches_key(group)))
                .or_else(|| s.groups.iter().find(|group| group.name == name || matches_key(group)))
        }
        _ => None,
    };
    g.map(|g| g.id).ok_or_else(|| bad(cmd, "unknown `group`"))
}

fn duplicate_group(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.group_duplicate";
    let id = find_group(e, p, CMD)?;
    let s = e.session();
    let mut copy = s.group(id).cloned().ok_or_else(|| bad(CMD, "unknown `group`"))?;
    copy.name = group_copy_name(s, &copy.name);
    let key = GroupKey::next(s);
    key.assign(&mut copy);
    let s = e.session_mut();
    copy.id = GroupId(s.alloc());
    let result = json!({"group": copy.id, "name": copy.name, "key": key.to_string()});
    s.groups.push(copy);
    Ok(result)
}

fn show_only_group(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.group_show_only";
    let id = find_group(e, p, CMD)?;
    let s = e.session();
    let group = s.group(id).ok_or_else(|| bad(CMD, "unknown `group`"))?;
    let members: Vec<_> = s.tracks.iter().filter(|track| group.members.contains(&track.id)).map(|track| track.id).collect();
    if members.is_empty() {
        return Err(bad(CMD, "the group has no tracks to show"));
    }
    show_only_tracks(e, &members);
    Ok(json!({"tracks": members}))
}

fn pin_group(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.group_pin";
    let id = find_group(e, p, CMD)?;
    let session = e.session();
    let group = session.group(id).ok_or_else(|| bad(CMD, "unknown `group`"))?;
    let tracks: Vec<_> = group.members.iter().filter(|&&id| session.track(id).is_some()).copied().collect();
    if tracks.is_empty() {
        return Err(bad(CMD, "the group has no tracks to pin"));
    }
    let mut params = json!({"tracks": tracks});
    if let Some(value) = p.get("value") {
        params["value"] = json!(value.as_bool().ok_or_else(|| bad(CMD, "`value` must be true or false"))?);
    }
    flag(e, &params, CMD, |track, pinned| track.pinned = pinned, |track| track.pinned)
}

fn group_copy_name(s: &Session, name: &str) -> String {
    let mut n = 1usize;
    loop {
        let suffix = if n == 1 { " Copy".to_string() } else { format!(" Copy {n}") };
        let max = soundcraft_model::MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
        let mut candidate: String = name.chars().take(max).collect();
        candidate.push_str(&suffix);
        if !s.groups.iter().any(|group| group.name == candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn delete_group(e: &mut Engine, p: &Value) -> Result<Value> {
    let g = find_group(e, p, "track.ungroup")?;
    e.session_mut().groups.retain(|x| x.id != g);
    Ok(json!({}))
}

fn delete_active_groups(e: &mut Engine, _: &Value) -> Result<Value> {
    let deleted: Vec<_> = e.session().groups.iter().filter(|group| group.active).map(|group| group.id).collect();
    if !deleted.is_empty() {
        e.session_mut().groups.retain(|group| !group.active);
    }
    Ok(json!({"groups": deleted}))
}

fn toggle_all_group(e: &mut Engine, p: &Value) -> Result<Value> {
    let flag = soundcraft_model::ALL_MIX_GROUP_ACTIVE;
    let current = e.session().edit.flag(flag);
    let active = match p.get("active") {
        None => !current,
        Some(value) => value.as_bool().ok_or_else(|| bad("track.group_all", "`active` must be a boolean"))?,
    };
    if active != current {
        e.session_mut().edit.set_flag(flag, active);
    }
    Ok(json!({"active": active}))
}

fn toggle_group(e: &mut Engine, p: &Value) -> Result<Value> {
    let g = find_group(e, p, "track.group_toggle")?;
    let s = e.session_mut();
    let mut active = false;
    if let Some(gr) = s.groups.iter_mut().find(|x| x.id == g) {
        gr.active = !gr.active;
        active = gr.active;
    }
    Ok(json!({"active": active}))
}

fn suspend_groups(e: &mut Engine, p: &Value) -> Result<Value> {
    const FLAG: &str = soundcraft_model::GROUPS_SUSPENDED;
    let current = e.session().edit.flag(FLAG);
    let suspended = match p.get("suspended") {
        None => !current,
        Some(value) => value.as_bool().ok_or_else(|| bad("track.group_suspend", "`suspended` must be a boolean"))?,
    };
    if suspended != current {
        e.session_mut().edit.set_flag(FLAG, suspended);
    }
    Ok(json!({"suspended": suspended}))
}

fn prioritize_group(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.group_prioritize";
    let id = find_group(e, p, CMD)?;
    let index = e.session().groups.iter().position(|group| group.id == id).ok_or_else(|| bad(CMD, "unknown `group`"))?;
    if index != 0 {
        let groups = &mut e.session_mut().groups;
        let group = groups.remove(index);
        groups.insert(0, group);
    }
    Ok(json!({"group": id, "priority": 1}))
}

/// Change an existing group's name, membership and Edit/Mix linking. Omitted fields keep their value.
fn modify_group(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.group_modify";
    let g = find_group(e, p, CMD)?;
    let key = requested_group_key(e.session(), p, Some(g), CMD)?;
    let controls = group_core_attrs(p, CMD)?;
    let send_attrs = soundcraft_model::SEND_LEVEL_GROUP_ATTRIBUTES;
    let insert_attrs = soundcraft_model::INSERT_PARAM_GROUP_ATTRIBUTES;
    let send_levels = group_slot_attrs(p, CMD, "send_levels", &send_attrs)?;
    let insert_params = group_slot_attrs(p, CMD, "insert_params", &insert_attrs)?;
    let playlists = group_playlist_link(p, CMD)?;
    let follow_shared = group_follow_shared(p, CMD)?;
    // Absent `tracks` leaves membership alone; present, it replaces it. Only an array counts, so a
    // mistyped param can't silently swap the members for whatever happens to be selected.
    let members = match p.get("tracks") {
        None => None,
        Some(Value::Array(_)) => {
            let mut t = tracks_param(e, CMD, p)?;
            // A track listed twice would take every linked move twice over.
            let mut seen = std::collections::HashSet::new();
            t.retain(|id| seen.insert(*id));
            if t.is_empty() {
                return Err(bad(CMD, "a group needs at least one track"));
            }
            Some(t)
        }
        Some(_) => return Err(bad(CMD, "`tracks` must be an array of track ids or names")),
    };
    let name = match str_param(p, "name") {
        None => None,
        Some(n) => {
            let n = n.trim();
            if n.is_empty() {
                return Err(bad(CMD, "`name` must not be empty"));
            }
            // `find_group` resolves by name, so duplicates would make a group unaddressable.
            if e.session().groups.iter().any(|x| x.name == n && x.id != g) {
                return Err(bad(CMD, format!("a group named `{n}` already exists")));
            }
            let mut n = n.to_string();
            soundcraft_model::truncate_chars(&mut n, soundcraft_model::MAX_NAME_CHARS);
            Some(n)
        }
    };
    let s = e.session_mut();
    if members.as_ref().is_some_and(|members| s.group(g).is_some_and(|group| group.members != *members)) {
        playlist_groups::initialize_group(s, g);
    }
    let Some(gr) = s.groups.iter_mut().find(|x| x.id == g) else { return Err(bad(CMD, "unknown `group`")) };
    if let Some(n) = name {
        gr.name = n;
    }
    if let Some(m) = members {
        gr.members = m;
    }
    gr.edit = bool_or(p, "edit", gr.edit);
    gr.mix = bool_or(p, "mix", gr.mix);
    if let Some(controls) = controls {
        gr.attributes.retain(|attr| {
            !soundcraft_model::CORE_MIX_GROUP_ATTRIBUTES.contains(&attr.as_str()) && attr != soundcraft_model::MIX_GROUP_PAN_ATTRIBUTE
        });
        gr.attributes.extend(controls);
    }
    for (attrs, enabled) in [(send_attrs.as_slice(), send_levels), (insert_attrs.as_slice(), insert_params)] {
        if let Some(enabled) = enabled {
            gr.attributes.retain(|attr| !attrs.contains(&attr.as_str()));
            gr.attributes.extend(enabled);
        }
    }
    if let Some(playlists) = playlists {
        playlist_groups::set_link(gr, playlists);
    }
    if let Some(key) = key {
        key.assign(gr);
    }
    if let Some(follows) = follow_shared {
        group_links::set_follows_shared(gr, follows);
    }
    Ok(
        json!({"group": g, "name": gr.name, "tracks": gr.members, "edit": gr.edit, "mix": gr.mix, "follow_shared": group_links::follows_shared(gr), "key": GroupKey::of(gr).to_string()}),
    )
}

fn group_follow_shared(params: &Value, command: &str) -> Result<Option<bool>> {
    params.get("follow_shared").map(|value| value.as_bool().ok_or_else(|| bad(command, "`follow_shared` must be a boolean"))).transpose()
}

fn shared_group_links(e: &mut Engine, params: &Value) -> Result<Value> {
    const CMD: &str = "track.group_shared_links";
    let mix_controls: Vec<_> = group_core_and_pan().collect();
    let sends = soundcraft_model::SEND_LEVEL_GROUP_ATTRIBUTES;
    let inserts = soundcraft_model::INSERT_PARAM_GROUP_ATTRIBUTES;
    let updates = [
        (mix_controls.as_slice(), group_core_attrs(params, CMD)?),
        (sends.as_slice(), group_slot_attrs(params, CMD, "send_levels", &sends)?),
        (inserts.as_slice(), group_slot_attrs(params, CMD, "insert_params", &inserts)?),
    ];
    for (controls, enabled) in updates {
        if let Some(enabled) = enabled {
            group_links::set_shared(&mut e.session_mut().edit, controls, &enabled);
        }
    }
    Ok(json!({"attributes": group_links::shared_attributes(&e.session().edit)}))
}

fn group_playlist_link(params: &Value, command: &str) -> Result<Option<bool>> {
    params.get("playlists").map(|value| value.as_bool().ok_or_else(|| bad(command, "`playlists` must be a boolean"))).transpose()
}

fn assign_vca(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "track.vca";
    let tracks = tracks_required(e, id, p)?;
    let vca = match p.get("vca") {
        Some(Value::Null) => None,
        _ => track_param(e, id, p, "vca")?,
    };
    let preserve_automation = bool_or(p, "preserve_automation", false);
    if let Some(vca) = vca {
        if e.session().track(vca).is_none_or(|track| track.kind != TrackKind::Vca) {
            return Err(bad(id, "`vca` must be a VCA Master track"));
        }
        if preserve_automation {
            return Err(bad(id, "preserve_automation requires removing the VCA assignment"));
        }
    }
    let s = e.session_mut();
    // Snapshot controllers before editing any targets so detaching several selected tracks
    // always uses the original levels.
    let controllers: std::collections::BTreeMap<_, _> = if preserve_automation {
        let ids: std::collections::BTreeSet<_> = tracks.iter().filter_map(|id| s.track(*id)?.mixer.vca).collect();
        ids.into_iter().filter_map(|id| s.track(TrackId(id)).filter(|track| track.kind == TrackKind::Vca).map(|track| (id, track.clone()))).collect()
    } else {
        Default::default()
    };
    for id in tracks {
        if let Some(track) = s.track_mut(id) {
            if let Some(controller) = track.mixer.vca.and_then(|id| controllers.get(&id)) {
                duplicate_vca::coalesce(track, controller, true);
            }
            track.mixer.vca = vca.map(|vca| vca.0);
        }
    }
    Ok(json!({"vca": vca}))
}

fn duplicate(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.duplicate";
    let tracks = tracks_required(e, CMD, p)?;
    let count = match p.get("count") {
        None => 1,
        Some(value) => {
            value.as_u64().filter(|count| (1..=128).contains(count)).ok_or_else(|| bad(CMD, "`count` must be an integer from 1 to 128"))?
        }
    };
    let playlists = bool_or(p, "playlists", true);
    let active = bool_or(p, "active_playlist", playlists);
    // Calls using only the legacy flag keep empty alternate playlist definitions when it is off.
    let alternates = p.get("alternate_playlists").and_then(Value::as_bool);
    let keep_alternates = alternates.unwrap_or(true);
    let copy_alternates = alternates.unwrap_or(playlists);
    let automation = bool_or(p, "automation", true);
    let inserts = bool_or(p, "inserts", true);
    let sends = bool_or(p, "sends", true);
    let independent_vca = bool_or(p, "independent_vca", false);
    let s = e.session_mut();
    let mut out = Vec::new();
    for t in tracks {
        let Some(idx) = s.track_index(t) else { continue };
        let assignments: Vec<_> = soundcraft_model::output_fanout::routes(s, &s.tracks[idx]).collect();
        let mut template = s.tracks[idx].clone();
        template.frozen = false;
        if !keep_alternates {
            template.playlists = std::mem::take(&mut template.playlists).into_iter().nth(template.active_playlist).into_iter().collect();
            template.active_playlist = 0;
        }
        for (index, playlist) in template.playlists.iter_mut().enumerate() {
            let copy = if index == template.active_playlist { active } else { copy_alternates };
            if !copy {
                playlist.clips.clear();
            }
        }
        if !automation {
            template.automation.clear();
        }
        if independent_vca
            && let Some(controller) = template.mixer.vca.take().and_then(|vca| s.track(TrackId(vca))).filter(|t| t.kind == TrackKind::Vca)
        {
            duplicate_vca::coalesce(&mut template, controller, automation);
        }
        if !inserts {
            template.mixer.inserts.fill(None);
        }
        if !sends {
            template.mixer.sends.fill(None);
        }
        let name = format!("{}.dup", template.name);
        for offset in 1..=count as usize {
            let mut track = template.clone();
            track.id = TrackId(s.alloc());
            track.name = s.unique_track_name(&name);
            if track.kind == TrackKind::Master {
                s.edit.set_flag(&soundcraft_model::inactive_output_flag(track.id), true);
            }
            for clip in track.playlists.iter_mut().flat_map(|playlist| &mut playlist.clips) {
                clip.id = s.new_clip_id();
            }
            if s.edit.track_unpitched(t) {
                s.edit.set_track_unpitched(track.id, true);
            }
            for (slot, send) in track.mixer.sends.iter().enumerate() {
                if send.is_some() && s.edit.flag(&soundcraft_model::inactive_send_flag(t, slot)) {
                    s.edit.set_flag(&soundcraft_model::inactive_send_flag(track.id, slot), true);
                }
                if send.is_some() && s.edit.flag(&soundcraft_model::stereo_send_pan_link_flag(t, slot)) {
                    s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(track.id, slot), true);
                }
            }
            let id = track.id;
            out.push(id);
            s.tracks.insert(idx + offset, track);
            if assignments.len() > 1 {
                soundcraft_model::output_fanout::set(s, id, &assignments);
                let inactive = s.edit.flag(&soundcraft_model::inactive_output_flag(t));
                s.edit.set_flag(&soundcraft_model::inactive_output_flag(id), inactive);
            }
        }
    }
    soundcraft_model::header_selection::set(&mut s.edit, &out);
    Ok(json!({"tracks": out}))
}

fn split_mono(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.split_into_mono", p)?;
    let s = e.session_mut();
    let mut out = Vec::new();
    let mut mono_sources = std::collections::BTreeMap::new();
    let mut copied_samples = 0usize;
    for t in tracks {
        let Some(src) = s.track(t).cloned() else { continue };
        if src.channels() < 2 || src.kind != TrackKind::Audio {
            continue;
        }
        for ch in 0..src.channels() {
            let suffix = match (src.channels(), ch) {
                (2, 0) => "L".to_string(),
                (2, 1) => "R".to_string(),
                _ => format!("{}", ch + 1),
            };
            let id = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(&format!("{}.{suffix}", src.name)));
            crate::no_input::assign_first_input(s, id);
            let mut clips = src.clips().to_vec();
            for c in &mut clips {
                c.id = s.new_clip_id();
                if let ClipContent::Audio { source, .. } = &mut c.content {
                    let audio =
                        s.pool.get(*source).ok_or_else(|| bad("track.split_into_mono", format!("audio unavailable for clip `{}`", c.name)))?;
                    let channels = audio.buffer.channels.len();
                    if channels == 0 {
                        return Err(bad("track.split_into_mono", format!("audio has no channels for clip `{}`", c.name)));
                    }
                    // Match the renderer's channel wrapping when a track is wider than its source.
                    // An already-mono source can be shared without copying it.
                    if channels > 1 {
                        let key = (*source, ch % channels);
                        let mono = if let Some(&id) = mono_sources.get(&key) {
                            id
                        } else {
                            let samples =
                                audio.buffer.channels.get(key.1).ok_or_else(|| bad("track.split_into_mono", "source channel unavailable"))?;
                            copied_samples = copied_samples
                                .checked_add(samples.len())
                                .filter(|&n| n <= crate::io::MAX_IMPORT_SAMPLES)
                                .ok_or_else(|| bad("track.split_into_mono", "split would copy too much audio"))?;
                            // Keep the full channel: the cloned clips retain their offsets, stretch,
                            // gain and fades, and every reader sees genuine mono media (including saves).
                            let buf = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples.clone()] };
                            let original = s.source(*source);
                            let name = format!("{}.{suffix}.wav", original.map_or(c.name.as_str(), |source| source.name.as_str()));
                            let time_reference = original.map_or(0, |source| source.time_reference);
                            let id = crate::io::add_source(s, &name, buf, None, soundcraft_model::FileFormat::Wav);
                            if let Some(source) = s.sources.iter_mut().find(|source| source.id == id) {
                                source.time_reference = time_reference;
                            }
                            mono_sources.insert(key, id);
                            id
                        };
                        *source = mono;
                    }
                }
                c.name = format!("{}.{suffix}", c.name);
            }
            if let Some(tr) = s.track_mut(id) {
                tr.mixer.pan = vec![if ch == 0 { -1.0 } else { 1.0 }];
                if let Some(pl) = tr.playlist_mut() {
                    pl.clips = clips;
                }
            }
            out.push(id);
        }
    }
    Ok(json!({"tracks": out}))
}

fn flag(
    e: &mut Engine,
    p: &Value,
    cmd: &str,
    set: fn(&mut soundcraft_model::Track, bool),
    get: fn(&soundcraft_model::Track) -> bool,
) -> Result<Value> {
    let tracks = tracks_required(e, cmd, p)?;
    let explicit = p.get("inactive").or_else(|| p.get("hidden")).or_else(|| p.get("value")).or_else(|| p.get("ticks")).and_then(Value::as_bool);
    let s = e.session_mut();
    let target = explicit.unwrap_or_else(|| !tracks.iter().all(|t| s.track(*t).is_some_and(get)));
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            set(tr, target);
        }
    }
    Ok(json!({"value": target, "tracks": tracks}))
}

fn visibility_selection(s: &Session) -> soundcraft_time::Range {
    if s.edit.link_timeline_edit { s.edit.selection } else { s.edit.timeline_selection }
}

fn show_in_selection(e: &mut Engine, _: &Value) -> Result<Value> {
    let range = visibility_selection(e.session());
    if range.is_empty() {
        return Err(bad("track.show_in_selection", "make a timeline selection first"));
    }
    let s = e.session();
    let matches: Vec<_> =
        s.tracks.iter().filter(|track| track.clips().iter().any(|clip| clip.range().overlaps(&range))).map(|track| track.id).collect();
    show_only_tracks(e, &matches);
    Ok(json!({"tracks": matches}))
}

fn show_only_tracks(e: &mut Engine, tracks: &[TrackId]) {
    let s = e.session();
    let matching: HashSet<_> = tracks.iter().copied().collect();
    // Keep the folder headers needed to reveal a matching member in the Edit window.
    let mut ancestors = HashSet::new();
    for &id in tracks {
        let mut parent = s.track(id).and_then(|track| track.folder);
        while let Some(folder) = parent.filter(|id| ancestors.insert(*id)) {
            parent = s.track(folder).and_then(|track| track.folder);
        }
    }
    let hidden = |id| !matching.contains(&id) && !ancestors.contains(&id);
    if s.tracks.iter().any(|track| track.hidden != hidden(track.id) || (ancestors.contains(&track.id) && !track.folder_open)) {
        for track in &mut e.session_mut().tracks {
            track.hidden = hidden(track.id);
            track.folder_open |= ancestors.contains(&track.id);
        }
    }
}

/// A routing folder owns its summing bus; never reuse a user bus with the same name.
pub(super) fn unique_folder_bus_name(s: &Session, base: &str, own: Option<soundcraft_model::BusId>) -> String {
    for suffix in 1..=s.busses.len().saturating_add(2) {
        let candidate = if suffix == 1 { base.to_string() } else { format!("{base} {suffix}") };
        if !s.busses.iter().any(|bus| bus.name.eq_ignore_ascii_case(&candidate) && Some(bus.id) != own) {
            return candidate;
        }
    }
    format!("{base} {}", s.busses.len().saturating_add(3))
}

fn move_to_folder(e: &mut Engine, p: &Value, routing: bool) -> Result<Value> {
    let command = if routing { "track.move_to_new_folder" } else { "track.move_to_new_basic_folder" };
    let tracks = tracks_required(e, command, p)?;
    let tracks = if routing { tracks } else { root_tracks(e.session(), tracks) };
    let name = str_param(p, "name").map(str::to_string);
    let s = e.session_mut();
    let first_idx = tracks.iter().filter_map(|t| s.track_index(*t)).min().unwrap_or(0);
    let fid = s.add_track(TrackKind::Folder, ChannelFormat::Stereo, Some(name.as_deref().unwrap_or("Folder")));
    // Place the folder above its first member.
    if let Some(i) = s.track_index(fid) {
        let f = s.tracks.remove(i);
        s.tracks.insert(first_idx.min(s.tracks.len()), f);
    }
    // A basic folder is a list container and does not create a summing path.
    let bus = routing.then(|| {
        let name = s.track(fid).map_or("Folder", |folder| folder.name.as_str());
        let bus_name = unique_folder_bus_name(s, &format!("{name} Bus"), None);
        let bus = s.add_bus(&bus_name, ChannelFormat::Stereo);
        if let Some(folder) = s.track_mut(fid) {
            folder.mixer.input = Route::Bus(bus);
        }
        bus
    });
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            tr.folder = Some(fid);
            if tr.mixer.output == Route::Main
                && let Some(bus) = bus
            {
                tr.mixer.output = Route::Bus(bus);
            }
        }
    }
    place_under(s, fid, &tracks);
    Ok(json!({"folder": fid, "bus": bus}))
}

fn folder_toggle(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.folder_toggle";
    let id = track_param(e, CMD, p, "track")?.ok_or_else(|| bad(CMD, "`track` required"))?;
    let s = e.session();
    let folder = s.track(id).filter(|track| track.is_folder()).ok_or_else(|| bad(CMD, "`track` must be a folder"))?;
    let parent = folder.folder;
    let open = bool_or(p, "open", !folder.folder_open);
    let mut targets = std::collections::HashSet::from([id]);
    match p.get("scope") {
        None => {}
        Some(scope) => match scope.as_str() {
            Some("single") => {}
            Some("siblings") => targets.extend(s.tracks.iter().filter(|t| t.id != id && t.is_folder() && t.folder == parent).map(|t| t.id)),
            Some("recursive") => targets.extend(s.tracks.iter().filter(|t| t.id != id && t.is_folder() && in_folder(s, t.id, id)).map(|t| t.id)),
            _ => return Err(bad(CMD, "`scope` must be `single`, `siblings`, or `recursive`")),
        },
    }
    for track in &mut e.session_mut().tracks {
        if targets.contains(&track.id) {
            track.folder_open = open;
        }
    }
    Ok(json!({"open": open}))
}

fn sibling_anchor(e: &Engine) -> Option<TrackId> {
    let s = e.session();
    soundcraft_model::header_selection::tracks(s).into_iter().find(|id| s.track(*id).is_some_and(|track| track.folder.is_some()))
}

fn select_headers(e: &mut Engine, params: &Value) -> Result<Value> {
    if e.session().edit.link_track_edit {
        return super::edit::select(e, params);
    }
    let tracks = super::tracks_param(e, "track.select_headers", params)?;
    if tracks != e.header_tracks() {
        soundcraft_model::header_selection::set(&mut e.session_mut().edit, &tracks);
    }
    Ok(json!({"tracks":tracks}))
}

fn select_siblings(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.select_siblings";
    let id = track_param(e, CMD, p, "track")?.or_else(|| sibling_anchor(e)).ok_or_else(|| bad(CMD, "select a track inside a folder"))?;
    let s = e.session();
    let parent = s.track(id).and_then(|track| track.folder).filter(|parent| s.track(*parent).is_some_and(Track::is_folder));
    let parent = parent.ok_or_else(|| bad(CMD, "the track has no parent folder"))?;
    let siblings: Vec<_> = s.tracks.iter().filter(|track| track.folder == Some(parent)).map(|track| track.id).collect();
    select_headers(e, &json!({"tracks": siblings, "exact": true}))
}

/// Keep a folder's members together immediately below it, preserving their relative order.
fn place_under(s: &mut Session, folder: TrackId, tracks: &[TrackId]) {
    // Moving a folder also moves its complete subtree as one stable block.
    let moved: Vec<_> = s
        .tracks
        .iter()
        .filter(|track| track.id != folder && (tracks.contains(&track.id) || tracks.iter().any(|root| in_folder(s, track.id, *root))))
        .cloned()
        .collect();
    let moved_ids: Vec<_> = moved.iter().map(|track| track.id).collect();
    s.tracks.retain(|track| !moved_ids.contains(&track.id));
    let ids: Vec<TrackId> = s.tracks.iter().map(|track| track.id).collect();
    let Some(folder_index) = ids.iter().position(|track| *track == folder) else { return };
    let mut insert_at = folder_index + 1;
    while ids.get(insert_at).is_some_and(|track| in_folder(s, *track, folder)) {
        insert_at += 1;
    }
    for (offset, track) in moved.into_iter().enumerate() {
        s.tracks.insert((insert_at + offset).min(s.tracks.len()), track);
    }
}

fn folder_bus(s: &Session, folder: TrackId) -> Option<Route> {
    s.track(folder).map(|folder| folder.mixer.input.clone()).filter(|route| matches!(route, Route::Bus(_)))
}

/// The summing bus owned by a routing folder.
fn owned_folder_bus(s: &Session, folder: TrackId) -> Option<soundcraft_model::BusId> {
    let folder = s.track(folder).filter(|track| track.kind == TrackKind::Folder)?;
    match folder.mixer.input {
        Route::Bus(id) => Some(id),
        _ => None,
    }
}

/// Whether a bus is still routed through by a track that survives deleting
/// `deleted`, ignoring the output slots of `folder`'s own members, which the
/// delete reroutes to the parent folder's bus. A folder owns its input bus
/// only when this is false: `track.input` or a session file can point a
/// folder at a bus that other tracks already use (#914).
fn bus_used_beyond_folder(s: &Session, bus: soundcraft_model::BusId, deleted: &[TrackId], folder: TrackId) -> bool {
    let route = Route::Bus(bus);
    s.tracks.iter().filter(|track| !deleted.contains(&track.id)).any(|track| {
        track.mixer.input == route
            || track.mixer.sends.iter().flatten().any(|send| send.target == route)
            || (track.mixer.output == route && !in_folder(s, track.id, folder))
            || soundcraft_model::output_fanout::additional(&s.edit, track.id).any(|output| output == route)
    })
}

/// Keep only the selected roots so selecting a folder and one of its children preserves the subtree.
fn root_tracks(s: &Session, tracks: Vec<TrackId>) -> Vec<TrackId> {
    tracks.iter().copied().filter(|track| !tracks.iter().any(|root| root != track && in_folder(s, *track, *root))).collect()
}

fn move_into_folder(e: &mut Engine, p: &Value) -> Result<Value> {
    let folder = track_param(e, "track.move_to_folder", p, "folder")?.ok_or_else(|| bad("track.move_to_folder", "`folder` required"))?;
    let tracks = tracks_required(e, "track.move_to_folder", p)?;
    let session = e.session_mut();
    if !session.track(folder).is_some_and(Track::is_folder) {
        return Err(bad("track.move_to_folder", "`folder` is not a folder track"));
    }
    // A folder cannot go inside itself or one of its descendants.
    let tracks: Vec<TrackId> = tracks.into_iter().filter(|track| *track != folder && !in_folder(session, folder, *track)).collect();
    let tracks = root_tracks(session, tracks);
    if tracks.is_empty() {
        return Err(bad("track.move_to_folder", "nothing to move into that folder"));
    }
    let bus = folder_bus(session, folder);
    for track in &tracks {
        let old_bus = session.track(*track).and_then(|track| track.folder).and_then(|parent| folder_bus(session, parent));
        if let Some(moved) = session.track_mut(*track) {
            moved.folder = Some(folder);
            if let Some(bus) = &bus
                && (moved.mixer.output == Route::Main || Some(&moved.mixer.output) == old_bus.as_ref())
            {
                moved.mixer.output = bus.clone();
            }
        }
    }
    place_under(session, folder, &tracks);
    Ok(json!({"folder": folder, "moved": tracks.len()}))
}

fn remove_from_folder(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.remove_from_folder", p)?;
    let session = e.session_mut();
    let tracks = root_tracks(session, tracks);
    let mut removed = 0;
    for track in &tracks {
        let Some(folder) = session.track(*track).and_then(|track| track.folder) else { continue };
        let bus = folder_bus(session, folder);
        let parent = session.track(folder).and_then(|folder| folder.folder);
        let parent_bus = parent.and_then(|parent| folder_bus(session, parent));
        if let Some(moved) = session.track_mut(*track) {
            moved.folder = parent;
            if bus.as_ref() == Some(&moved.mixer.output) {
                moved.mixer.output = parent_bus.unwrap_or(Route::Main);
            }
            removed += 1;
        }
        let moved: Vec<_> =
            session.tracks.iter().filter(|candidate| candidate.id == *track || in_folder(session, candidate.id, *track)).cloned().collect();
        let moved_ids: Vec<_> = moved.iter().map(|candidate| candidate.id).collect();
        session.tracks.retain(|candidate| !moved_ids.contains(&candidate.id));
        if let Some(folder_index) = session.track_index(folder) {
            let mut insert_at = folder_index + 1;
            while session.tracks.get(insert_at).is_some_and(|candidate| in_folder(session, candidate.id, folder)) {
                insert_at += 1;
            }
            for (offset, moved) in moved.into_iter().enumerate() {
                session.tracks.insert((insert_at + offset).min(session.tracks.len()), moved);
            }
        }
    }
    Ok(json!({"removed": removed}))
}

/// The nearest ancestor folder of `folder` that is not itself being deleted (walks at most 64 levels).
fn surviving_parent(s: &Session, deleted: &[TrackId], folder: TrackId) -> Option<TrackId> {
    let mut parent = s.track(folder).and_then(|folder| folder.folder);
    for _ in 0..64 {
        match parent {
            Some(candidate) if deleted.contains(&candidate) => parent = s.track(candidate).and_then(|folder| folder.folder),
            _ => break,
        }
    }
    parent
}

/// Clear inputs and sends that used the removed bus; outputs that used it move to `replacement`.
fn reroute_deleted_bus(s: &mut Session, bus: soundcraft_model::BusId, replacement: &Route) {
    soundcraft_model::output_fanout::remove_bus(&mut s.edit, bus);
    for track in &mut s.tracks {
        if track.mixer.input == Route::Bus(bus) {
            track.mixer.input = Route::None;
        }
        if track.mixer.output == Route::Bus(bus) {
            track.mixer.output = replacement.clone();
        }
        for (slot, send) in track.mixer.sends.iter_mut().enumerate() {
            if send.as_ref().is_some_and(|send| send.target == Route::Bus(bus)) {
                *send = None;
                s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(track.id, slot), false);
            }
        }
    }
}

fn delete(e: &mut Engine, p: &Value) -> Result<Value> {
    delete_impl(e, p, bool_or(p, "preserve_playlists", false))
}

fn delete_impl(e: &mut Engine, p: &Value, preserve_playlists: bool) -> Result<Value> {
    let mut tracks = tracks_required(e, "track.delete", p)?;
    let include = match p.get("include_members") {
        Some(value) => value.as_bool().ok_or_else(|| bad("track.delete", "`include_members` must be true or false"))?,
        None => false,
    };
    if include {
        include_folder_members(e.session(), &mut tracks);
    }
    let s = e.session_mut();
    if soundcraft_model::metronome::routed_track(s).is_some_and(|click| tracks.contains(&click)) {
        soundcraft_model::metronome::set_routed_track(s, None);
        s.edit.click = false;
    }
    if preserve_playlists {
        return retain_tracks(e, &tracks);
    }
    let removed_busses: Vec<_> = tracks
        .iter()
        .filter_map(|folder| {
            let bus = owned_folder_bus(s, *folder)?;
            let parent = surviving_parent(s, &tracks, *folder);
            let replacement = parent.and_then(|parent| folder_bus(s, parent)).unwrap_or(Route::Main);
            // A bus that surviving tracks route through is shared, not the
            // folder's own: keep it, and every route to it, when the folder
            // goes (#914).
            (!bus_used_beyond_folder(s, bus, &tracks, *folder)).then_some((bus, replacement))
        })
        .collect();
    // Promote children of deleted folders and repair only routes that used the deleted
    // folder's own bus. Custom outputs remain untouched.
    let mut promoted = Vec::new();
    for child in &s.tracks {
        if tracks.contains(&child.id) {
            continue;
        }
        let Some(folder) = child.folder.filter(|folder| tracks.contains(folder)) else { continue };
        let parent = surviving_parent(s, &tracks, folder);
        promoted.push((child.id, folder_bus(s, folder), parent, parent.and_then(|parent| folder_bus(s, parent))));
    }
    for (child, old_bus, parent, parent_bus) in promoted {
        if let Some(child) = s.track_mut(child) {
            child.folder = parent;
            if old_bus.as_ref() == Some(&child.mixer.output) {
                child.mixer.output = parent_bus.unwrap_or(Route::Main);
            }
        }
    }
    let removed_clips: HashSet<_> = s
        .tracks
        .iter()
        .filter(|track| tracks.contains(&track.id))
        .flat_map(|track| track.playlists.iter().flat_map(|playlist| playlist.clips.iter().map(|clip| clip.id)))
        .collect();
    for &track in &tracks {
        crate::io::freeze::unfreeze_track(s, track);
    }
    s.tracks.retain(|t| !tracks.contains(&t.id));
    for &track in &tracks {
        soundcraft_model::output_fanout::clear(&mut s.edit, track);
        s.edit.set_track_unpitched(track, false);
        for slot in 0..soundcraft_model::SEND_SLOTS {
            s.edit.set_flag(&soundcraft_model::inactive_send_flag(track, slot), false);
            s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(track, slot), false);
        }
    }
    s.edit.selected_tracks.retain(|t| !tracks.contains(t));
    s.edit.selected_clips.retain(|clip| !removed_clips.contains(clip));
    for g in &mut s.groups {
        g.members.retain(|t| !tracks.contains(t));
    }
    for (bus, replacement) in removed_busses {
        s.busses.retain(|candidate| candidate.id != bus);
        reroute_deleted_bus(s, bus, &replacement);
    }
    Ok(json!({"deleted": tracks.len()}))
}

/// Hide a deleted track and its playlists instead of dropping them. The track is inactive and muted,
/// so it neither sounds nor appears, but its takes survive a save and reopen for reassignment.
fn retain_tracks(e: &mut Engine, tracks: &[TrackId]) -> Result<Value> {
    let s = e.session_mut();
    let mut retained = Vec::new();
    for &track in tracks {
        let Some(entry) = s.track_mut(track) else { continue };
        if !entry.kind.has_playlist() || entry.playlists.is_empty() {
            continue;
        }
        entry.hidden = true;
        entry.inactive = true;
        entry.mixer.mute = true;
        entry.mixer.solo = false;
        entry.mixer.record_arm = false;
        s.edit.set_flag(&format!("track.retained.{}", track.0), true);
        retained.push(track);
    }
    let retained_clips: std::collections::HashSet<_> = s
        .tracks
        .iter()
        .filter(|track| retained.contains(&track.id))
        .flat_map(|track| track.playlists.iter())
        .flat_map(|playlist| playlist.clips.iter().map(|clip| clip.id))
        .collect();
    s.edit.selected_tracks.retain(|track| !retained.contains(track));
    s.edit.selected_clips.retain(|clip| !retained_clips.contains(clip));
    for group in &mut s.groups {
        group.members.retain(|track| !retained.contains(track));
    }
    Ok(json!({"deleted": retained.len(), "retained": retained}))
}

fn retained_playlists(e: &mut Engine, _: &Value) -> Result<Value> {
    let session = e.session();
    let tracks: Vec<_> = session
        .tracks
        .iter()
        .filter(|track| session.edit.flag(&format!("track.retained.{}", track.id.0)))
        .map(|track| {
            let playlists: Vec<_> = track
                .playlists
                .iter()
                .enumerate()
                .map(|(index, playlist)| json!({"index":index,"name":playlist.name,"clips":playlist.clips.len()}))
                .collect();
            json!({"track":track.id,"name":track.name,"active":track.active_playlist,"playlists":playlists})
        })
        .collect();
    Ok(json!({"tracks":tracks}))
}

fn reassign_playlist(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.reassign_playlist";
    let from = track_param(e, CMD, p, "from")?.ok_or_else(|| bad(CMD, "`from` required"))?;
    let to = track_param(e, CMD, p, "to")?.ok_or_else(|| bad(CMD, "`to` required"))?;
    if from == to {
        return Err(bad(CMD, "choose different source and destination tracks"));
    }
    let remove_source = bool_or(p, "remove_source", true);
    let index = match p.get("playlist").and_then(Value::as_u64) {
        Some(index) => usize::try_from(index).map_err(|_| bad(CMD, "`playlist` is too large"))?,
        None => e.session().track(from).map_or(0, |track| track.active_playlist),
    };
    let s = e.session_mut();
    let source = s.track(from).ok_or_else(|| bad(CMD, "unknown source track"))?;
    if !s.edit.flag(&format!("track.retained.{}", from.0)) {
        return Err(bad(CMD, "the source track is not a retained deleted track"));
    }
    let playlist = source.playlists.get(index).ok_or_else(|| bad(CMD, "no such playlist"))?;
    let mut clips = playlist.clips.clone();
    let ids: Vec<_> = (0..clips.len()).map(|_| s.new_clip_id()).collect();
    let target = s.track_mut(to).ok_or_else(|| bad(CMD, "unknown destination track"))?;
    if !target.kind.has_playlist() {
        return Err(bad(CMD, "the destination track cannot hold clips"));
    }
    for (clip, id) in clips.iter_mut().zip(ids) {
        clip.id = id;
        clip.muted = false;
    }
    let count = clips.len();
    if let Some(playlist) = target.playlist_mut() {
        playlist.clips.extend(clips);
        playlist.sort();
    }
    if remove_source {
        s.tracks.retain(|track| track.id != from);
        s.edit.set_flag(&format!("track.retained.{}", from.0), false);
        s.edit.selected_tracks.retain(|track| *track != from);
        for group in &mut s.groups {
            group.members.retain(|track| *track != from);
        }
    }
    Ok(json!({"clips":count, "removed":remove_source}))
}

fn unpitched(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "track.unpitched";
    if p.get("tracks").is_some_and(|tracks| !tracks.is_array()) {
        return Err(bad(id, "tracks must be an array of track ids or names"));
    }
    let tracks = tracks_required(e, id, p)?;
    let unpitched = p.get("unpitched").and_then(Value::as_bool).ok_or_else(|| bad(id, "give unpitched as true or false"))?;
    let s = e.session();
    if tracks.iter().any(|track| s.track(*track).is_none_or(|track| !track.kind.is_midi())) {
        return Err(bad(id, "only MIDI and Instrument tracks have a pitched setting"));
    }
    if tracks.iter().any(|&track| s.edit.track_unpitched(track) != unpitched) {
        let s = e.session_mut();
        for &track in &tracks {
            s.edit.set_track_unpitched(track, unpitched);
        }
    }
    Ok(json!({"tracks": tracks, "unpitched": unpitched}))
}

fn include_folder_members(s: &Session, tracks: &mut Vec<TrackId>) {
    let folders: Vec<_> = tracks.iter().copied().filter(|id| s.track(*id).is_some_and(Track::is_folder)).collect();
    let selected: HashSet<_> = tracks.iter().copied().collect();
    tracks.extend(
        s.tracks.iter().filter(|track| !selected.contains(&track.id) && folders.iter().any(|&folder| in_folder(s, track.id, folder))).map(|t| t.id),
    );
}

fn rename(e: &mut Engine, p: &Value) -> Result<Value> {
    let t = track_param(e, "track.rename", p, "track")?.ok_or_else(|| bad("track.rename", "`track` required"))?;
    let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad("track.rename", "`name` required"))?;
    // Validate the stored name, including its existing 64-character limit.
    let name: String = name.chars().take(crate::track_names::TRACK_NAME_LIMIT).collect();
    let s = e.session();
    if s.tracks.iter().any(|x| x.name == name && x.id != t) {
        return Err(bad("track.rename", format!("a track named `{name}` already exists")));
    }
    let bus = s.track(t).and_then(|track| match (track.kind, &track.mixer.input) {
        (TrackKind::Folder, Route::Bus(bus)) => Some(*bus),
        _ => None,
    });
    let track = s.track(t).ok_or_else(|| bad("track.rename", "unknown track"))?;
    if track.name == name
        && bus.is_none_or(|id| {
            let expected = unique_folder_bus_name(s, &format!("{name} Bus"), Some(id));
            s.bus(id).is_none_or(|bus| bus.name == expected)
        })
    {
        return Ok(json!({"name": name}));
    }
    let s = e.session_mut();
    if let Some(track) = s.track_mut(t) {
        track.name.clone_from(&name);
    }
    if let Some(bus) = bus {
        let bus_name = unique_folder_bus_name(s, &format!("{name} Bus"), Some(bus));
        if let Some(bus) = s.busses.iter_mut().find(|candidate| candidate.id == bus) {
            bus.name = bus_name;
        }
    }
    Ok(json!({"name": name}))
}

fn rename_batch(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.rename_batch";
    let tracks = tracks_required(e, CMD, p)?;
    let base = p.get("base").map(|value| value.as_str().ok_or_else(|| bad(CMD, "`base` must be a string"))).transpose()?.unwrap_or("");
    let number = |key, default| {
        p.get(key)
            .map(|value| value.as_u64().ok_or_else(|| bad(CMD, format!("`{key}` must be a nonnegative integer"))))
            .transpose()
            .map(|value| value.unwrap_or(default))
    };
    let start = number("start", 1)?;
    let digits = usize::try_from(number("digits", 2)?).map_err(|_| bad(CMD, "Number of places must be between 1 and 20"))?;
    let renames = crate::track_names::numbered(e.session(), &tracks, base, start, digits).map_err(|error| bad(CMD, error))?;
    if renames.iter().any(|row| row.original != row.name) {
        let session = e.session_mut();
        for row in &renames {
            if let Some(track) = session.track_mut(row.track) {
                track.name.clone_from(&row.name);
            }
        }
    }
    Ok(json!({"renames": renames}))
}

fn comments(e: &mut Engine, p: &Value) -> Result<Value> {
    let t = track_param(e, "track.comments", p, "track")?.ok_or_else(|| bad("track.comments", "`track` required"))?;
    let c = str_param(p, "comments").unwrap_or_default().to_string();
    if let Some(tr) = e.session_mut().track_mut(t) {
        tr.comments = c;
    }
    Ok(json!({}))
}

fn color(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.color", p)?;
    let c = match p.get("color") {
        Some(Value::Array(a)) if a.len() == 3 => {
            let v: Vec<u8> = a.iter().map(|x| x.as_u64().unwrap_or(0).min(255) as u8).collect();
            [v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0), v.get(2).copied().unwrap_or(0)]
        }
        Some(v) if v.is_u64() => soundcraft_model::TRACK_COLORS.get(v.as_u64().unwrap_or(0) as usize % 16).copied().unwrap_or([128, 128, 128]),
        _ => return Err(bad("track.color", "`color` must be [r,g,b] or a palette index")),
    };
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            tr.color = c;
        }
    }
    Ok(json!({"color": c}))
}

fn height(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.height", p)?;
    let h = match p.get("height").and_then(Value::as_f64) {
        Some(points) => TrackHeight::from_points(points as f32),
        None => str_param(p, "height").and_then(TrackHeight::from_id).ok_or_else(|| bad("track.height", "unknown height"))?,
    };
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            tr.height = h;
        }
    }
    Ok(json!({"height": h}))
}

fn height_step(e: &mut Engine, p: &Value, taller: bool) -> Result<Value> {
    let tracks = tracks_required(e, if taller { "track.height_up" } else { "track.height_down" }, p)?;
    let mut steps = Vec::new();
    for tr in tracks.iter().filter_map(|t| e.session().track(*t)) {
        let h = tr.height.step(taller);
        if h != tr.height {
            steps.push((tr.id, h));
        }
    }
    if !steps.is_empty() {
        let s = e.session_mut();
        for (t, h) in &steps {
            if let Some(tr) = s.track_mut(*t) {
                tr.height = *h;
            }
        }
    }
    Ok(json!({"changed": steps.len()}))
}

fn view(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.view", p)?;
    let v = str_param(p, "view").ok_or_else(|| bad("track.view", "`view` required"))?.to_string();
    use super::clip_analysis::ELASTIC_ANALYSIS_VIEW;
    use soundcraft_model::{VOLUME_COMPOSITE_VIEW, track_has_volume_trim};
    let ok =
        matches!(v.as_str(), "waveform" | "blocks" | "notes" | "regions" | "clip_gain" | "playlists" | VOLUME_COMPOSITE_VIEW | ELASTIC_ANALYSIS_VIEW)
            || soundcraft_model::AutoParam::parse(&v).is_some();
    if !ok {
        return Err(bad("track.view", format!("unknown view `{v}`")));
    }
    if v == VOLUME_COMPOSITE_VIEW && tracks.iter().any(|&id| !e.session().track(id).is_some_and(track_has_volume_trim)) {
        return Err(bad("track.view", "choose tracks with volume trim"));
    }
    if v == ELASTIC_ANALYSIS_VIEW && tracks.iter().any(|&id| !e.session().track(id).is_some_and(|track| track.kind == TrackKind::Audio)) {
        return Err(bad("track.view", "the Elastic Analysis view is available on audio tracks"));
    }
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            tr.view = v.clone();
        }
    }
    Ok(json!({"view": v}))
}

fn move_track(e: &mut Engine, p: &Value) -> Result<Value> {
    let t = track_param(e, "track.move", p, "track")?.ok_or_else(|| bad("track.move", "`track` required"))?;
    let to = i64_or(p, "to", 0).max(0) as usize;
    let s = e.session_mut();
    if let Some(i) = s.track_index(t) {
        let tr = s.tracks.remove(i);
        s.tracks.insert(to.min(s.tracks.len()), tr);
    }
    Ok(json!({}))
}

fn sort_tracks(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session();
    let mut children = HashMap::<Option<TrackId>, Vec<&Track>>::new();
    let ids: HashSet<_> = s.tracks.iter().map(|track| track.id).collect();
    for track in &s.tracks {
        children.entry(track.folder.filter(|parent| ids.contains(parent))).or_default().push(track);
    }
    match str_param(p, "by") {
        Some("name") => {
            for peers in children.values_mut() {
                peers.sort_by_cached_key(|track| track.name.to_lowercase());
            }
        }
        Some("type") => {
            for peers in children.values_mut() {
                peers.sort_by_key(|track| TrackKind::ALL.iter().position(|kind| *kind == track.kind));
            }
        }
        _ => return Err(bad("track.sort", "`by` must be name or type")),
    }
    // Walk the sorted sibling lists in order so entire folder subtrees move with their headers.
    let mut pending: Vec<_> = children.remove(&None).unwrap_or_default().into_iter().rev().collect();
    let mut order = Vec::with_capacity(s.tracks.len());
    while let Some(track) = pending.pop() {
        order.push(track.id);
        pending.extend(children.remove(&Some(track.id)).into_iter().flatten().rev());
    }
    if order.len() != s.tracks.len() {
        return Err(bad("track.sort", "the track folder hierarchy contains a cycle"));
    }
    if !s.tracks.iter().map(|track| track.id).eq(order.iter().copied()) {
        let positions: HashMap<_, _> = order.iter().enumerate().map(|(index, &id)| (id, index)).collect();
        e.session_mut().tracks.sort_by_key(|track| positions[&track.id]);
    }
    Ok(json!({"tracks": order}))
}

fn render_boundary(e: &Engine, p: &Value, cmd: &str, tracks: &[TrackId]) -> Result<Option<usize>> {
    let Some(value) = p.get("through_slot") else { return Ok(None) };
    let slot = value
        .as_u64()
        .filter(|slot| *slot < soundcraft_model::INSERT_SLOTS as u64)
        .map(|slot| slot as usize)
        .ok_or_else(|| bad(cmd, "`through_slot` must be a zero-based insert slot"))?;
    if let Some(track) =
        tracks.iter().filter_map(|id| e.session().track(*id)).find(|track| track.mixer.inserts.get(slot).and_then(Option::as_ref).is_none())
    {
        return Err(bad(cmd, format!("{}: there is no insert in slot {}", track.name, slot + 1)));
    }
    Ok(Some(slot))
}

fn freeze(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.freeze";
    let tracks = tracks_required(e, CMD, p)?;
    let boundary = render_boundary(e, p, CMD, &tracks)?;
    let value = match p.get("value") {
        Some(value) => value.as_bool().ok_or_else(|| bad(CMD, "`value` must be a boolean"))?,
        None => boundary.is_some() || !tracks.iter().all(|track| e.session().track(*track).is_some_and(|track| track.frozen)),
    };
    if boundary.is_some() && !value {
        return Err(bad(CMD, "`through_slot` applies when freezing a track"));
    }
    let through = boundary.unwrap_or(soundcraft_model::INSERT_SLOTS - 1);
    for &id in &tracks {
        if value {
            let s = e.session();
            let same_cache = s
                .track(id)
                .and_then(|track| soundcraft_model::freeze::cache(s, track))
                .is_some_and(|cache| cache.through == through && s.pool.contains(cache.source));
            if !same_cache {
                crate::io::freeze::freeze_track(e, id, through)?;
            }
        } else {
            crate::io::freeze::unfreeze_track(e.session_mut(), id);
        }
    }
    Ok(json!({"tracks": tracks, "value": value}))
}

const FREEZE_KINDS: [TrackKind; 3] = [TrackKind::Audio, TrackKind::Aux, TrackKind::Instrument];

/// Tracks with available freeze audio, including tracks made inactive after freezing.
pub fn frozen_track_ids(s: &soundcraft_model::Session) -> impl Iterator<Item = TrackId> + '_ {
    soundcraft_model::freeze::caches(&s.edit)
        .filter_map(|(id, cache)| (s.pool.contains(cache.source) && s.track(id).is_some_and(|track| track.frozen)).then_some(id))
}

fn freeze_all(e: &mut Engine, params: &Value) -> Result<Value> {
    const CMD: &str = "track.freeze_all";
    let kinds = match params.get("types") {
        None => FREEZE_KINDS.to_vec(),
        Some(value) => {
            let kinds = value.as_array().filter(|values| !values.is_empty()).ok_or_else(|| bad(CMD, "Choose at least one track type"))?;
            kinds
                .iter()
                .map(|kind| {
                    kind.as_str()
                        .and_then(TrackKind::from_id)
                        .filter(|kind| FREEZE_KINDS.contains(kind))
                        .ok_or_else(|| bad(CMD, "Choose `audio`, `aux`, or `instrument` track types"))
                })
                .collect::<Result<Vec<_>>>()?
        }
    };
    let s = e.session();
    let selected = s.tracks.iter().filter(|track| kinds.contains(&track.kind));
    let freeze_next = |track: &&soundcraft_model::Track| {
        !soundcraft_model::freeze::cache(s, track).is_some_and(|cache| s.pool.contains(cache.source))
            && crate::io::freeze::eligible_for_global_freeze(s, track)
    };
    let value = match params.get("value") {
        Some(value) => value.as_bool().ok_or_else(|| bad(CMD, "`value` must be a boolean"))?,
        None => selected.clone().any(|track| freeze_next(&track)),
    };
    let tracks: Vec<_> = if value {
        selected.filter(freeze_next).map(|track| track.id).collect()
    } else {
        selected.filter(|track| track.frozen).map(|track| track.id).collect()
    };
    for &id in &tracks {
        if value {
            crate::io::freeze::freeze_track(e, id, soundcraft_model::INSERT_SLOTS - 1)?;
        } else {
            crate::io::freeze::unfreeze_track(e.session_mut(), id);
        }
    }
    Ok(json!({"tracks": tracks, "value": value}))
}

fn commit(e: &mut Engine, p: &Value) -> Result<Value> {
    use crate::io::{CommitAutomation, CommitLayout, CommitOptions, CommitPrecision, CommitSourceAction};
    let flag = |key: &str| match p.get(key) {
        Some(value) => value.as_bool().ok_or_else(|| bad("track.commit", format!("`{key}` must be a boolean"))),
        None => Ok(false),
    };
    let layout = match (flag("preserve_clips")?, flag("merge_tails")?) {
        (_, true) => CommitLayout::MergeTails,
        (true, false) => CommitLayout::Separate,
        _ => CommitLayout::Consolidated,
    };
    let render_selection = flag("selection")? || ["start", "end", "length"].iter().any(|key| p.get(key).is_some());
    let selection = if render_selection {
        let range = range_param(e, "track.commit", p)?;
        if range.is_empty() {
            return Err(bad("track.commit", "select a non-empty time range to commit"));
        }
        Some(range)
    } else {
        None
    };
    let mut tracks = tracks_required(e, "track.commit", p)?;
    let grouped = match p.get("placement").map(Value::as_str) {
        None | Some(Some("adjacent")) => false,
        Some(Some("grouped")) => true,
        _ => return Err(bad("track.commit", "`placement` must be `adjacent` or `grouped`")),
    };
    if grouped {
        tracks.sort_by_key(|id| e.session().track_index(*id));
    }
    let mut out = Vec::new();
    let mut last_source = None;
    let through = render_boundary(e, p, "track.commit", &tracks)?;
    let source_action = match p.get("source_action").map(Value::as_str) {
        None | Some(Some("hide_inactive")) => CommitSourceAction::HideInactive,
        Some(Some("keep")) => CommitSourceAction::Keep,
        Some(Some("inactive")) => CommitSourceAction::Inactive,
        _ => return Err(bad("track.commit", "`source_action` must be `keep`, `inactive`, or `hide_inactive`")),
    };
    let mix_automation = match p.get("mix_automation").map(Value::as_str) {
        None => CommitAutomation::Legacy,
        Some(Some("editable")) => CommitAutomation::Editable,
        Some(Some("bake")) => CommitAutomation::Bake,
        _ => return Err(bad("track.commit", "`mix_automation` must be `editable` or `bake`")),
    };
    let through = if mix_automation == CommitAutomation::Bake {
        if let Some(boundary) = through
            && let Some(source) = tracks
                .iter()
                .filter_map(|track| e.session().track(*track))
                .find(|track| track.mixer.inserts.iter().skip(boundary + 1).any(Option::is_some))
        {
            return Err(bad(
                "track.commit",
                format!("`{}` still has inserts after that slot. Render the full chain to bake its mix automation", source.name),
            ));
        }
        None
    } else {
        through
    };
    let copy_sends = p.get("copy_sends").map(|_| flag("copy_sends")).transpose()?;
    let copy_groups = flag("copy_groups")?;
    let precision = p
        .get("bit_depth")
        .map(|value| {
            let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            CommitPrecision::parse(&text).ok_or_else(|| bad("track.commit", "`bit_depth` must be 16, 24, or 32f"))
        })
        .transpose()?;
    let options = CommitOptions { layout, selection, through, source_action, grouped, mix_automation, copy_sends, copy_groups, precision };
    if flag("include_plugin_returns")?
        && let Some(committed) = crate::io::commit_with_plugin_returns(e, &tracks, options)?
    {
        last_source = committed.last().map(|(source, _)| *source);
        out.extend(committed.into_iter().map(|(_, created)| created));
    } else {
        for track in tracks {
            let committed = crate::io::commit_track_with_options(e, track, options)?;
            if !committed.is_empty() {
                out.extend(committed);
                last_source = Some(track);
            }
        }
    }
    if grouped && let Some(anchor) = last_source.and_then(|id| e.session().track_index(id)) {
        // Results were appended in document order. Move that contiguous block after its last source.
        e.session_mut().tracks[anchor + 1..].rotate_right(out.len());
    }
    Ok(json!({"tracks": out}))
}

fn bypass_inserts(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.bypass_inserts", p)?;
    let s = e.session_mut();
    let target = p
        .get("bypass")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| !tracks.iter().all(|t| s.track(*t).is_some_and(|tr| tr.mixer.inserts.iter().flatten().all(|i| i.bypass))));
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            for i in tr.mixer.inserts.iter_mut().flatten() {
                i.bypass = target;
            }
        }
    }
    Ok(json!({"bypass": target}))
}

fn create_click(e: &mut Engine, _: &Value) -> Result<Value> {
    Ok(json!({"track": add_click_track(e.session_mut())}))
}

fn add_click_track(s: &mut Session) -> TrackId {
    let id = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Click"));
    if let Some(t) = s.track_mut(id) {
        t.comments = "click".into();
    }
    s.edit.click = true;
    id
}

/// Route a new session's metronome through an existing Click strip or create one.
pub(super) fn create_routed_click(s: &mut Session) {
    let track = soundcraft_model::metronome::routed_track(s)
        .filter(|id| s.track(*id).is_some())
        .or_else(|| s.tracks.iter().find(|track| track.kind == TrackKind::Aux && track.comments == "click").map(|track| track.id))
        .unwrap_or_else(|| add_click_track(s));
    soundcraft_model::metronome::set_routed_track(s, Some(track));
    s.edit.click = true;
}

fn new_playlist(e: &mut Engine, p: &Value, dup: bool) -> Result<Value> {
    use soundcraft_model::playlist_generation::{self, TakeGeneration};
    let tracks = tracks_required(e, "track.playlist_new", p)?;
    let name = str_param(p, "name");
    let at_top = bool_or(p, "at_top", false);
    let s = e.session_mut();
    let mut written = HashSet::new();
    let mut created = Vec::new();
    for driver in tracks {
        if written.contains(&driver) {
            continue;
        }
        let groups: Vec<_> = playlist_groups::linked_groups(s, driver).map(|group| (group.id, group.members.clone())).collect();
        let mut members = vec![driver];
        for (id, peers) in &groups {
            playlist_groups::initialize_group(s, *id);
            members.extend(peers.iter().copied().filter(|&peer| s.track(peer).is_some_and(|track| track.kind.has_playlist())));
        }
        let generation = if groups.is_empty() {
            None
        } else {
            let number = members
                .iter()
                .flat_map(|&track| playlist_generation::generations(&s.edit, track))
                .map(|(_, generation)| generation.number)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            Some(TakeGeneration { id: s.alloc(), number })
        };
        for track in members.into_iter().filter(|track| written.insert(*track)) {
            let mut clips = if dup { s.track(track).map_or_else(Vec::new, |track| track.clips().to_vec()) } else { Vec::new() };
            for clip in &mut clips {
                clip.id = s.new_clip_id();
            }
            let Some(owner) = s.track_mut(track) else { continue };
            let number = generation.map_or(owner.playlists.len() as u64 + 1, |generation| generation.number);
            let name = name.map(str::to_owned).unwrap_or_else(|| format!("{}.{number:02}", owner.name));
            let index = if at_top { 0 } else { owner.playlists.len() };
            owner.playlists.insert(index, Playlist { name, clips });
            owner.active_playlist = index;
            if at_top {
                shift_playlist_designations(s, track);
            }
            if let Some(generation) = generation {
                playlist_generation::set(&mut s.edit, track, index, generation);
            }
            created.push(track);
        }
    }
    Ok(json!({"tracks": created}))
}

// Indexed designations still refer to the same playlists after inserting at the top.
fn shift_playlist_designations(s: &mut Session, track: TrackId) {
    for kind in ["target", "recent"] {
        if let Some(index) = s.edit.values.get_mut(&format!("playlist.{kind}.{}", track.0))
            && index.is_finite()
            && *index >= 0.0
        {
            *index += 1.0;
        }
    }
    soundcraft_model::playlist_lane::reindex(&mut s.edit, track, |index| index.checked_add(1));
}

fn select_playlist(e: &mut Engine, p: &Value) -> Result<Value> {
    const COMMAND: &str = "track.playlist_select";
    let tracks = tracks_required(e, COMMAND, p)?;
    let idx = p.get("index").and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok());
    let name = str_param(p, "name");
    let s = e.session();
    let explicit = tracks
        .into_iter()
        .filter_map(|id| s.track(id))
        .map(|track| {
            idx.or_else(|| name.and_then(|name| track.playlists.iter().position(|playlist| playlist.name == name)))
                .filter(|index| *index < track.playlists.len())
                .map(|index| (track.id, index))
                .ok_or_else(|| bad(COMMAND, "no such playlist"))
        })
        .collect::<Result<Vec<_>>>()?;
    let choices = playlist_groups::expand(s, &explicit);
    let s = e.session_mut();
    let mut empty_tracks = Vec::new();
    for (id, choice) in choices {
        let Some(track) = s.track_mut(id) else { continue };
        match choice {
            playlist_groups::TakeSelection::Index(index) => track.active_playlist = index,
            playlist_groups::TakeSelection::Missing(generation) => {
                let index = track.playlists.len();
                track.playlists.push(Playlist::new(&format!("{}.{:02}", track.name, generation.number)));
                track.active_playlist = index;
                soundcraft_model::playlist_generation::set(&mut s.edit, id, index, generation);
                empty_tracks.push(id);
            }
        }
    }
    Ok(if empty_tracks.is_empty() { json!({}) } else { json!({"empty_tracks": empty_tracks}) })
}

pub(crate) fn parse_route(s: &soundcraft_model::Session, v: &str) -> Route {
    match v.to_ascii_lowercase().as_str() {
        "" | "none" | "no input" | "no output" => Route::None,
        "main" | "out 1-2" | "master" => Route::Main,
        _ => s.bus_by_name(v).map_or_else(|| Route::Hardware(v.to_string()), |b| Route::Bus(b.id)),
    }
}

fn master_path_in_use(session: &Session, owner: TrackId, path: &Route) -> bool {
    session.tracks.iter().any(|track| {
        track.id != owner
            && track.kind == TrackKind::Master
            && !track.inactive
            && &track.mixer.output == path
            && !session.edit.flag(&soundcraft_model::inactive_output_flag(track.id))
    })
}

fn assignment_active(e: &mut Engine, p: &Value, input: bool) -> Result<Value> {
    use soundcraft_model::{inactive_input_flag, inactive_output_flag, supports_input_deactivation, supports_output_deactivation};

    let command = if input { "track.input_active" } else { "track.output_active" };
    let track = tracks_required(e, command, p)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    let supported = if input { supports_input_deactivation } else { supports_output_deactivation };
    if e.session().track(track).is_none_or(|track| !supported(track)) {
        let reason =
            if input { "the track has no audio input assignment to switch" } else { "the track has no main or bus output assignment to switch" };
        return Err(bad(command, reason));
    }
    let flag = if input { inactive_input_flag(track) } else { inactive_output_flag(track) };
    let current = !e.session().edit.flag(&flag);
    let active = match p.get("active") {
        Some(value) => value.as_bool().ok_or_else(|| bad(command, "`active` must be a boolean"))?,
        None => !current,
    };
    if active != current {
        if input && e.transport.recording && e.session().track(track).is_some_and(|track| track.mixer.record_arm) {
            return Err(bad(command, "stop recording before changing an armed track's input assignment"));
        }
        if !input
            && active
            && e.session()
                .track(track)
                .is_some_and(|owner| owner.kind == TrackKind::Master && master_path_in_use(e.session(), track, &owner.mixer.output))
        {
            return Err(bad(command, "another active Master already controls this path"));
        }
        e.session_mut().edit.set_flag(&flag, !active);
    }
    Ok(json!({"track": track, "active": active}))
}

fn output_assignments(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::output_fanout;
    const COMMAND: &str = "track.output_assignments";
    let tracks = tracks_required(e, COMMAND, p)?;
    let outputs = p.get("outputs").and_then(Value::as_array).ok_or_else(|| bad(COMMAND, "provide an array of output paths"))?;
    let session = e.session();
    let mut routes = Vec::new();
    for output in outputs {
        let route = if let Some(id) = output.as_u64() {
            Route::Bus(soundcraft_model::BusId(id))
        } else if let Some(name) = output.as_str() {
            parse_route(session, name)
        } else {
            return Err(bad(COMMAND, "choose the main output or an existing bus"));
        };
        if !matches!(route, Route::Main) && !matches!(route, Route::Bus(bus) if session.bus(bus).is_some()) {
            return Err(bad(COMMAND, "choose the main output or an existing bus"));
        }
        if !routes.contains(&route) {
            routes.push(route);
        }
    }
    if tracks.iter().any(|&id| session.track(id).is_none_or(|track| !output_fanout::supports(track))) {
        return Err(bad(COMMAND, "choose an audio, instrument, or return track that supports direct output assignments"));
    }
    let session = e.session_mut();
    for &track in &tracks {
        output_fanout::set(session, track, &routes);
    }
    Ok(json!({"tracks": tracks, "outputs": routes}))
}

fn route(e: &mut Engine, p: &Value, input: bool) -> Result<Value> {
    let key = if input { "input" } else { "output" };
    let tracks = tracks_required(e, "track.route", p)?;
    let v = str_param(p, key).ok_or_else(|| bad("track.route", format!("`{key}` required")))?.to_string();
    let create_bus = bool_or(p, "create_bus", true);
    let s = e.session_mut();
    let paths = if input { soundcraft_model::io_paths::input_paths(&s.edit) } else { Vec::new() };
    let named_input = soundcraft_model::io_paths::find_input(&paths, &v);
    let hardware = input && bool_or(p, "hardware", named_input.is_some() && s.bus_by_name(&v).is_none());
    let mut r = if hardware { Route::Hardware(named_input.map_or_else(|| v.clone(), |path| path.name.clone())) } else { parse_route(s, &v) };
    if let Route::Hardware(name) = &r
        && !hardware
        && create_bus
        && !name.to_ascii_lowercase().starts_with("in ")
        // A MIDI input (device and channel) of a MIDI or instrument track, see `MidiInput`.
        && !name.starts_with("MIDI:")
    {
        let fmt = tracks
            .first()
            .and_then(|t| s.track(*t))
            .map_or(ChannelFormat::Stereo, |t| if t.kind == TrackKind::Aux { t.format } else { ChannelFormat::Stereo });
        r = Route::Bus(s.add_bus(&name.clone(), fmt));
    }
    for t in &tracks {
        if input {
            super::midi_studio::forget_binding(s, *t);
        }
        if input && s.track(*t).is_some_and(|track| track.mixer.input != r) {
            s.edit.set_flag(&soundcraft_model::inactive_input_flag(*t), false);
        }
        if !input && s.track(*t).is_some_and(|track| track.kind == TrackKind::Master && track.mixer.output != r) {
            let inactive = !matches!(r, Route::Main | Route::Bus(_)) || master_path_in_use(s, *t, &r);
            s.edit.set_flag(&soundcraft_model::inactive_output_flag(*t), inactive);
        }
        if !input {
            soundcraft_model::output_fanout::clear(&mut s.edit, *t);
        }
        if let Some(tr) = s.track_mut(*t) {
            if input {
                tr.mixer.input = r.clone();
            } else {
                tr.mixer.output = r.clone();
            }
        }
    }
    Ok(json!({key: r}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_midi_input_is_kept_as_typed_and_never_becomes_a_bus() {
        use soundcraft_model::MidiInput;
        let mut e = Engine::default();
        let id = e.execute("track.new", &json!({"name": "Keys", "kind": "instrument"})).unwrap()["tracks"][0].as_u64().unwrap();
        let mut set = |input: &str| {
            e.execute("track.input", &json!({"tracks": [id], "input": input})).unwrap();
            assert_eq!(e.session().busses.len(), 0, "{input}: no bus is made for a MIDI input");
            e.session().track(soundcraft_model::TrackId(id)).unwrap().mixer.input.clone()
        };
        // (what is typed, the device and channel the track listens to)
        let cases: [(&str, Option<&str>, Option<u8>); 12] = [
            ("MIDI:*:*", None, None),
            ("MIDI:1:*", None, Some(0)),
            ("MIDI:16:Pad", Some("Pad"), Some(15)),
            ("MIDI:*:Keys", Some("Keys"), None),
            // A device name may hold colons (ALSA names do): only the first one after the channel splits.
            ("MIDI:3:Launchkey MK3:MIDI 1", Some("Launchkey MK3:MIDI 1"), Some(2)),
            // An empty device means every device.
            ("MIDI:5:", None, Some(4)),
            ("MIDI:*:", None, None),
            // Channels outside 1–16 and other junk mean every channel; nothing fails.
            ("MIDI:0:Pad", Some("Pad"), None),
            ("MIDI:17:Pad", Some("Pad"), None),
            ("MIDI:-1:Pad", Some("Pad"), None),
            ("MIDI:abc:Pad", Some("Pad"), None),
            // Without the second colon it is not a device choice: everything.
            ("MIDI:7", None, None),
        ];
        for (typed, device, channel) in cases {
            let route = set(typed);
            assert_eq!(route, Route::Hardware(typed.to_string()), "kept as typed");
            assert_eq!(MidiInput::of(&route), MidiInput { device, channel }, "{typed}");
        }
        // The route a choice is stored as reads back as the same choice.
        let stored = MidiInput { device: Some("Launchkey MK3:MIDI 1"), channel: Some(9) }.route();
        let Route::Hardware(text) = &stored else { panic!("not a hardware route") };
        assert_eq!(MidiInput::of(&set(text)), MidiInput { device: Some("Launchkey MK3:MIDI 1"), channel: Some(9) });
        // "none" takes the choice away: all devices, all channels.
        assert_eq!(MidiInput::of(&set("none")), MidiInput::default());
    }

    #[test]
    fn direct_creation_remembers_the_last_successful_track_settings() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"rows": [{"kind": "midi"}, {"kind": "aux", "format": "stereo", "timebase": "ticks", "name": "Print"}]}))
            .unwrap();
        assert!(e.execute("track.new", &json!({"rows": [{"kind": "audio"}, {"kind": "unknown"}]})).is_err());
        let undo = e.undo_history().len();
        let result = e.run("track.new_from_last").unwrap();
        let created_id = serde_json::from_value(result["tracks"][0].clone()).unwrap();
        let created = e.session().track(created_id).unwrap();
        assert_eq!((created.kind, created.format, created.ticks_timebase), (TrackKind::Aux, ChannelFormat::Stereo, true));
        assert_ne!(created.name, "Print");
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());

        let result = e.execute("track.new_from_last", &json!({"audio": true})).unwrap();
        let audio = e.session().track(serde_json::from_value(result["tracks"][0].clone()).unwrap()).unwrap();
        assert_eq!((audio.kind, audio.format, audio.ticks_timebase), (TrackKind::Audio, ChannelFormat::Stereo, true));
        assert_eq!(e.session().tracks.len(), 3);
    }

    #[test]
    fn duplicate_repeats_each_track_in_one_undoable_operation() {
        use soundcraft_model::{AutoParam, Insert};
        use std::collections::HashSet;

        let mut e = crate::demo::demo_engine();
        let originals: Vec<_> = ["Kick", "Snare"].iter().map(|name| e.session().track_by_name(name).unwrap().id).collect();
        for id in &originals {
            let track = e.session_mut().track_mut(*id).unwrap();
            track.lane_mut(&AutoParam::Volume).set_point(200, -2.0);
            track.mixer.inserts[0] = Some(Insert::new("eq7"));
        }
        e.execute("edit.select", &json!({"tracks": originals, "exact": true})).unwrap();
        let undo = e.undo_history().len();
        let old_count = e.session().tracks.len();
        for count in [json!(0), json!(129), json!(1.5)] {
            assert!(e.execute("track.duplicate", &json!({"count": count})).is_err());
        }
        assert_eq!(e.undo_history().len(), undo);
        let result = e.execute("track.duplicate", &json!({"count": 3, "inserts": false})).unwrap();
        let copies: Vec<TrackId> = serde_json::from_value(result["tracks"].clone()).unwrap();
        let s = e.session();
        assert_eq!(s.edit.selected_tracks, copies);
        assert_eq!(s.tracks.len(), old_count + 6);
        assert_eq!(copies.iter().collect::<HashSet<_>>().len(), 6);
        assert_eq!(copies.iter().map(|id| &s.track(*id).unwrap().name).collect::<HashSet<_>>().len(), 6);
        let mut all_clips = HashSet::new();
        for (source, copies) in originals.iter().zip(copies.chunks_exact(3)) {
            let original = s.track(*source).unwrap();
            all_clips.extend(original.clips().iter().map(|c| c.id));
            for (index, id) in copies.iter().enumerate() {
                let copy = s.track(*id).unwrap();
                assert_eq!(s.track_index(copy.id).unwrap(), s.track_index(*source).unwrap() + index + 1);
                assert_eq!(copy.automation, original.automation);
                assert!(copy.mixer.inserts.iter().all(Option::is_none));
                assert!(!copy.clips().is_empty());
                assert_eq!(copy.clips().len(), original.clips().len());
                assert!(copy.clips().iter().all(|c| all_clips.insert(c.id)));
            }
        }
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session().tracks.len(), old_count);
        assert_eq!(e.session().edit.selected_tracks, originals);
    }

    #[test]
    fn duplicate_copies_current_and_alternate_playlists_independently() {
        let mut e = crate::demo::demo_engine();
        let source = e.session().track_by_name("Kick").unwrap().id;
        for name in ["Take Two", "Take Three"] {
            e.execute("track.playlist_duplicate", &json!({"track": source, "name": name})).unwrap();
        }
        let original = e.session().track(source).unwrap().clone();
        assert_ne!(original.active_playlist, 0);
        let active = original.playlist().unwrap();
        let mut copy = |params| {
            let result = e.execute("track.duplicate", &params).unwrap();
            let id = serde_json::from_value(result["tracks"][0].clone()).unwrap();
            e.session().track(id).unwrap().clone()
        };
        let current = copy(json!({"track": source, "active_playlist": true, "alternate_playlists": false}));
        assert_eq!(current.playlists.len(), 1);
        let current = current.playlist().unwrap();
        assert_eq!(current.name, active.name);
        assert!(!current.clips.is_empty());
        for (new, old) in current.clips.iter().zip(&active.clips) {
            assert_ne!(new.id, old.id);
            assert_eq!(new.range(), old.range());
        }
        assert_eq!(current.clips.len(), active.clips.len());
        let alternates = copy(json!({"track": source, "active_playlist": false, "alternate_playlists": true}));
        assert!(alternates.clips().is_empty());
        assert!(alternates.playlists.iter().enumerate().filter(|(i, _)| *i != alternates.active_playlist).all(|(_, p)| !p.clips.is_empty()));
        let legacy = copy(json!({"track": source, "playlists": false}));
        assert_eq!(legacy.playlists.len(), original.playlists.len());
        assert!(legacy.playlists.iter().all(|p| p.clips.is_empty()));
        let source = e.session().track(source).unwrap();
        assert_eq!(source.playlists, original.playlists);
        assert_eq!(source.active_playlist, original.active_playlist);
    }

    #[test]
    fn independent_vca_duplicate_keeps_rendered_volume_and_mute() {
        use soundcraft_model::{AutoParam, Clip, FileFormat};

        let mut e = Engine::default();
        e.execute("track.new", &json!({"name": "Voice"})).unwrap();
        e.execute("track.new", &json!({"name": "Controller", "kind": "vca"})).unwrap();
        e.execute("track.vca", &json!({"track": "Voice", "vca": "Controller"})).unwrap();

        let frames = 512;
        let s = e.session_mut();
        s.edit.click = false;
        let rate = s.sample_rate.hz();
        let tone = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; frames]] };
        let source = crate::io::add_source(s, "Signal.wav", tone, None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Signal", source, 0, 0, frames as i64);
        let original = s.track_by_name("Voice").unwrap().id;
        let controller = s.track_by_name("Controller").unwrap().id;
        let voice = s.track_mut(original).unwrap();
        voice.playlist_mut().unwrap().clips.push(clip);
        voice.lane_mut(&AutoParam::Volume).set_point(0, 8.0);
        voice.lane_mut(&AutoParam::Volume).set_point(350, 2.0);
        voice.lane_mut(&super::super::track_more::trim_param()).set_point(0, -10.0);
        voice.lane_mut(&AutoParam::Mute).set_point(0, 0.0);
        voice.lane_mut(&AutoParam::Mute).set_point(250, 1.0);
        voice.lane_mut(&AutoParam::Mute).set_point(300, 0.0);
        let vca = s.track_mut(controller).unwrap();
        vca.lane_mut(&AutoParam::Volume).set_point(0, 7.0);
        vca.lane_mut(&AutoParam::Volume).set_point(500, -5.0);
        vca.lane_mut(&AutoParam::Mute).set_point(0, 0.0);
        vca.lane_mut(&AutoParam::Mute).set_point(100, 1.0);
        vca.lane_mut(&AutoParam::Mute).set_point(200, 0.0);

        let result = e.execute("track.duplicate", &json!({"track": original, "independent_vca": true})).unwrap();
        let clone = serde_json::from_value(result["tracks"][0].clone()).unwrap();
        assert_eq!(e.session().track(clone).unwrap().mixer.vca, None);
        assert_eq!(e.session().track(original).unwrap().mixer.vca, Some(controller.0));
        let render = |s: &Session, voice| {
            let mut s = s.clone();
            s.tracks.retain(|track| track.id == voice || track.id == controller);
            let mut mix = soundcraft_mix::MixEngine::new(rate as f32, frames);
            let mut out = vec![vec![0.0; frames]; 2];
            mix.render(&s, 0, frames, &mut out);
            out.remove(0)
        };
        let before = render(e.session(), original);
        assert!(before[..100].iter().all(|sample| *sample > 0.0));
        assert!(before[100..200].iter().all(|sample| *sample == 0.0));
        assert!(before[200..250].iter().all(|sample| *sample > 0.0));
        assert!(before[250..300].iter().all(|sample| *sample == 0.0));
        assert!((before[15] - before[400]).abs() > 0.03);
        let independent = render(e.session(), clone);
        assert!(before.iter().zip(&independent).all(|(a, b)| (a - b).abs() < 1.0e-6));

        e.session_mut().track_mut(controller).unwrap().mixer.mute = true;
        assert!(render(e.session(), original).iter().all(|sample| *sample == 0.0));
        assert_eq!(render(e.session(), clone), independent);
    }

    #[test]
    fn selecting_siblings_uses_the_immediate_parent_even_with_active_edit_groups() {
        let mut e = crate::demo::demo_engine();
        for name in ["Band", "Drums", "Percussion"] {
            e.execute("track.new", &json!({"kind": "folder", "name": name})).unwrap();
        }
        for (tracks, folder) in [(vec!["Drums", "Bass"], "Band"), (vec!["Kick", "Percussion"], "Drums"), (vec!["Snare"], "Percussion")] {
            e.execute("track.move_to_folder", &json!({"tracks": tracks, "folder": folder})).unwrap();
        }
        e.execute("track.group", &json!({"tracks": ["Kick", "Bass"]})).unwrap();
        let undo = e.undo_history().len();
        let result = e.execute("track.select_siblings", &json!({"track": "Kick"})).unwrap();
        let s = e.session();
        let ids = [s.track_by_name("Kick").unwrap().id, s.track_by_name("Percussion").unwrap().id];
        assert_eq!(s.edit.selected_tracks, ids);
        assert_eq!(result["tracks"], json!(ids));
        assert_eq!(e.undo_history().len(), undo);
        assert_eq!(e.run("track.select_siblings").unwrap()["tracks"], json!(ids));
        assert!(e.execute("track.select_siblings", &json!({"track": "Band"})).is_err());
        assert_eq!(e.session().edit.selected_tracks, ids);
    }

    #[test]
    fn showing_tracks_in_selection_filters_active_clips_without_changing_playback() {
        use soundcraft_model::{Clip, FileFormat};

        let mut e = Engine::default();
        e.execute(
            "track.new",
            &json!({"rows": [
                {"kind": "folder", "name": "Band"}, {"name": "Overlap"}, {"name": "Touches start"},
                {"name": "Touches end"}, {"name": "Empty"}, {"name": "Alternate only"}
            ]}),
        )
        .unwrap();
        e.execute("track.move_to_folder", &json!({"tracks": ["Overlap", "Touches start"], "folder": "Band"})).unwrap();
        e.execute("track.folder_toggle", &json!({"track": "Band", "open": false})).unwrap();
        e.execute("track.hide", &json!({"track": "Overlap", "hidden": true})).unwrap();
        let undo = e.undo_history().len();
        assert!(e.run("track.show_in_selection").is_err());
        assert_eq!(e.undo_history().len(), undo);
        e.execute("edit.select", &json!({"start": 400, "end": 450})).unwrap();

        let frames = 512;
        let s = e.session_mut();
        s.edit.click = false;
        s.edit.link_timeline_edit = false;
        s.edit.timeline_selection = soundcraft_time::Range::new(100, 200);
        s.edit.selected_tracks.clear();
        let rate = s.sample_rate.hz();
        let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; frames]] };
        let source = crate::io::add_source(s, "Signal.wav", buffer, None, FileFormat::Wav);
        for (name, start, len) in [("Overlap", 99, 20), ("Touches start", 0, 100), ("Touches end", 200, 100), ("Alternate only", 120, 20)] {
            let clip = Clip::audio(s.new_clip_id(), name, source, 0, start, len);
            let track = s.tracks.iter_mut().find(|track| track.name == name).unwrap();
            if name == "Alternate only" {
                track.playlists.push(Playlist { name: "Other take".into(), clips: vec![clip] });
            } else {
                track.playlist_mut().unwrap().clips.push(clip);
            }
        }
        let render = |s: &Session| {
            let mut mix = soundcraft_mix::MixEngine::new(rate as f32, frames);
            let mut output = vec![vec![0.0; frames]; 2];
            mix.render(s, 0, frames, &mut output);
            output
        };
        let before = e.session().clone();
        let playback = render(&before);
        assert!(playback[0][25] > 0.0);
        assert!(playback[0][110] > 0.0);
        assert!(playback[0][250] > 0.0);

        let undo = e.undo_history().len();
        let result = e.run("track.show_in_selection").unwrap();
        let s = e.session();
        assert_eq!(result["tracks"], json!([s.track_by_name("Overlap").unwrap().id]));
        let visible: Vec<_> = s.tracks.iter().filter(|track| s.track_shown(track)).map(|track| track.name.as_str()).collect();
        assert_eq!(visible, ["Band", "Overlap"]);
        assert_eq!(s.edit.selection, before.edit.selection);
        assert_eq!(s.edit.timeline_selection, before.edit.timeline_selection);
        assert!(s.edit.selected_tracks.is_empty());
        for (now, old) in s.tracks.iter().zip(&before.tracks) {
            assert_eq!(now.id, old.id);
            assert_eq!(now.folder, old.folder);
            assert_eq!(now.playlists, old.playlists);
        }
        assert_eq!(render(s), playback);
        assert_eq!(e.undo_history().len(), undo + 1);
        e.run("track.show_in_selection").unwrap();
        assert_eq!(e.undo_history().len(), undo + 1);
        e.run("edit.undo").unwrap();
        let s = e.session();
        assert!(!s.track_by_name("Band").unwrap().folder_open);
        assert!(s.track_by_name("Overlap").unwrap().hidden);
        assert!(!s.track_by_name("Empty").unwrap().hidden);
    }

    #[test]
    fn folder_disclosure_can_scope_to_siblings_or_a_subtree() {
        let mut e = crate::demo::demo_engine();
        for name in ["Band", "Drums", "Percussion", "Vocals", "Unused"] {
            e.execute("track.new", &json!({"kind": "folder", "name": name})).unwrap();
        }
        for (tracks, folder) in [(vec!["Drums", "Vocals"], "Band"), (vec!["Percussion"], "Drums"), (vec!["Kick"], "Percussion")] {
            e.execute("track.move_to_folder", &json!({"tracks": tracks, "folder": folder})).unwrap();
        }
        e.execute("track.hide", &json!({"track": "Kick", "hidden": true})).unwrap();
        let open = |e: &Engine, name| e.session().track_by_name(name).unwrap().folder_open;
        let undo = e.undo_history().len();
        e.execute("track.folder_toggle", &json!({"track": "Drums", "scope": "siblings"})).unwrap();
        assert!(!open(&e, "Drums"));
        assert!(!open(&e, "Vocals"));
        assert!(open(&e, "Percussion"));
        assert!(open(&e, "Band"));
        assert!(open(&e, "Unused"));
        e.execute("track.folder_toggle", &json!({"track": "Drums", "scope": "recursive", "open": false})).unwrap();
        assert!(!open(&e, "Percussion"));
        e.execute("track.folder_toggle", &json!({"track": "Drums", "scope": "recursive"})).unwrap();
        assert!(open(&e, "Drums"));
        assert!(open(&e, "Percussion"));
        assert!(!open(&e, "Vocals"));
        assert!(open(&e, "Unused"));
        assert!(e.session().track_by_name("Kick").unwrap().hidden);
        assert_eq!(e.undo_history().len(), undo);
    }

    #[test]
    fn comp_from_alternate_playlist() {
        let mut e = crate::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").map(|t| t.id.0).unwrap();
        // Duplicate the playlist, then clear a range on the new active playlist and promote it back from the first.
        e.execute("track.playlist_duplicate", &json!({"track": kick})).unwrap();
        e.execute("edit.clear", &json!({"tracks": [kick], "start": {"seconds": 10.0}, "end": {"seconds": 12.0}})).unwrap();
        let gap = |e: &Engine| {
            e.session().track(soundcraft_model::TrackId(kick)).unwrap().playlist().unwrap().clip_at(e.session().sample_rate.samples(11.0)).is_none()
        };
        assert!(gap(&e));
        e.execute("track.playlist_promote", &json!({"track": kick, "playlist": 0, "start": {"seconds": 10.0}, "end": {"seconds": 12.0}})).unwrap();
        assert!(!gap(&e));
        assert!(e.execute("track.playlist_promote", &json!({"track": kick, "playlist": 1, "start": 0, "end": 10})).is_err());
    }

    #[test]
    fn delete_active_groups_preserves_disabled_groups_and_all_member_tracks() {
        let mut e = crate::demo::demo_engine();
        let edit = e.execute("track.group", &json!({"name": "Edit", "tracks": ["Kick", "Snare"], "mix": false})).unwrap()["group"].clone();
        let disabled = e.execute("track.group", &json!({"name": "Disabled", "tracks": ["Pad", "Bass"]})).unwrap()["group"].clone();
        let mix = e.execute("track.group", &json!({"name": "Mix", "tracks": ["Kick", "Bass"], "edit": false})).unwrap()["group"].clone();
        e.execute("track.group_toggle", &json!({"group": disabled})).unwrap();
        let saved = e.session_arc();
        let history = e.undo_history().len();
        assert_eq!(e.execute("track.delete_active_groups", &json!({})).unwrap()["groups"], json!([edit, mix]));
        assert_eq!(e.session().groups, [saved.groups[1].clone()]);
        assert_eq!(e.session().tracks, saved.tracks);
        assert_eq!(e.session().edit, saved.edit);
        assert_eq!(e.undo_history().len(), history + 1);

        let rev = e.revision;
        assert_eq!(e.execute("track.delete_active_groups", &json!({})).unwrap()["groups"], json!([]));
        assert_eq!(e.revision, rev);
        assert_eq!(e.undo_history().len(), history + 1);
        assert!(e.undo());
        assert_eq!(e.session(), saved.as_ref());
        assert!(e.redo());
        assert_eq!(e.session().groups, [saved.groups[1].clone()]);
    }

    #[test]
    fn group_links_only_the_named_mix_controls() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"rows": [{"name": "First"}, {"name": "Second"}]})).unwrap();
        let result = e.execute("track.group", &json!({"tracks": ["First", "Second"], "mix_controls": ["volume"]})).unwrap();
        let id = GroupId(result["group"].as_u64().unwrap());
        assert_eq!(e.session().group(id).unwrap().attributes, ["volume"]);

        e.execute("mix.volume", &json!({"track": "First", "delta_db": -3.0})).unwrap();
        e.execute("mix.mute", &json!({"track": "First", "value": true})).unwrap();
        let first = &e.session().track_by_name("First").unwrap().mixer;
        let second = &e.session().track_by_name("Second").unwrap().mixer;
        assert_eq!(first.volume_db, -3.0);
        assert_eq!(second.volume_db, -3.0);
        assert!(first.mute);
        assert!(!second.mute);

        let previous = e.session().group(id).unwrap().clone();
        assert!(e.execute("track.group_modify", &json!({"group": id,"mix_controls": ["bogus"], "name": "Rejected"})).is_err());
        assert_eq!(e.session().group(id), Some(&previous));
        e.execute("track.group_modify", &json!({"group": id, "mix_controls": []})).unwrap();
        assert!(e.session().group(id).unwrap().attributes.is_empty());
    }

    #[test]
    fn group_modify_changes_name_membership_and_linking() {
        let mut e = crate::demo::demo_engine();
        let g = e.execute("track.group", &json!({"tracks": ["Kick", "Snare"], "name": "Drums"})).unwrap()["group"].as_u64().unwrap();
        // Every field at once, the way the dialog submits it.
        let r = e.execute("track.group_modify", &json!({"group": g, "name": "Rhythm", "tracks": ["Kick", "Bass"], "edit": false})).unwrap();
        assert_eq!(r["name"], "Rhythm");
        let gr = e.session().groups.iter().find(|x| x.id.0 == g).unwrap().clone();
        assert_eq!(gr.name, "Rhythm");
        assert_eq!(gr.members, vec![e.session().track_by_name("Kick").unwrap().id, e.session().track_by_name("Bass").unwrap().id]);
        assert!(!gr.edit);
        assert!(gr.mix, "an omitted field keeps its value");
        assert_eq!(gr.letter, 'a', "the letter is the group's stable id and never changes");
        // Omitting `tracks` leaves membership alone rather than falling back to the selection.
        e.execute("edit.select", &json!({"tracks": ["Pad"], "exact": true})).unwrap();
        e.execute("track.group_modify", &json!({"group": g, "name": "Rhythm Section"})).unwrap();
        assert_eq!(e.session().groups.iter().find(|x| x.id.0 == g).unwrap().members, gr.members);
        // Resolving the group by its new name keeps working, so names stay unique and non-empty.
        e.execute("track.group", &json!({"tracks": ["Pad"], "name": "Pads"})).unwrap();
        assert!(e.execute("track.group_modify", &json!({"group": "Pads", "name": "Rhythm Section"})).is_err());
        assert!(e.execute("track.group_modify", &json!({"group": g, "name": "  "})).is_err());
        assert!(e.execute("track.group_modify", &json!({"group": g, "tracks": []})).is_err());
        assert!(e.execute("track.group_modify", &json!({"group": g, "tracks": "Kick"})).is_err(), "`tracks` must be an array");
        assert!(e.execute("track.group_modify", &json!({"group": g, "tracks": ["Kick", "Kick"]})).is_ok());
        assert_eq!(e.session().groups.iter().find(|x| x.id.0 == g).unwrap().members.len(), 1, "a repeated track is listed once");
        assert!(e.execute("track.group_modify", &json!({"group": 9999, "name": "x"})).is_err());
        assert_eq!(e.session().groups.iter().find(|x| x.id.0 == g).unwrap().name, "Rhythm Section", "a rejected call changes nothing");
    }

    #[test]
    fn folder_routes_members_through_its_bus() {
        let mut e = crate::demo::demo_engine();
        let r = e.execute("track.move_to_new_folder", &json!({"tracks": ["Kick", "Snare"], "name": "Drums"})).unwrap();
        assert!(r["bus"].is_u64());
        let s = e.session();
        let kick = s.track_by_name("Kick").unwrap();
        let snare = s.track_by_name("Snare").unwrap();
        let folder = s.tracks.iter().find(|track| track.kind == TrackKind::Folder).unwrap();
        assert!(matches!(kick.mixer.output, Route::Bus(_)));
        assert_eq!(folder.mixer.input, kick.mixer.output);
        assert_eq!(folder.mixer.input, snare.mixer.output);
        assert_eq!(s.track_index(folder.id).unwrap() + 1, s.track_index(kick.id).unwrap());
        assert_eq!(s.track_index(kick.id).unwrap() + 1, s.track_index(snare.id).unwrap());
    }

    #[test]
    fn a_basic_folder_preserves_the_members_routes_and_mix_through_collapse() {
        use soundcraft_time::Range;
        let mut session = Session::default();
        let main = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Direct"));
        let routed = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Routed"));
        let aux = session.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Mix return"));
        let bus = session.add_bus("Existing return", ChannelFormat::Mono);
        session.track_mut(routed).unwrap().mixer.output = Route::Bus(bus);
        session.track_mut(aux).unwrap().mixer.input = Route::Bus(bus);
        let source_audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.125; 1024]] };
        let source = crate::io::add_source(&mut session, "Folder fixture", source_audio, None, soundcraft_model::FileFormat::Wav);
        for (track, at) in [(main, 0), (routed, 512)] {
            let clip = soundcraft_model::Clip::audio(session.new_clip_id(), "Signal", source, 0, at, 1024);
            crate::edit::place_clip(&mut session, track, clip);
        }
        let mut e = Engine::new(session);
        e.execute("edit.select", &json!({"tracks": [main, routed]})).unwrap();
        let before = e.session().clone();
        let render = |session: &Session| soundcraft_mix::render_range(session, Range::new(0, 1536), 128);
        let expected = render(&before);
        assert!(expected[0][100] > 0.0 && expected[0][1300] > 0.0);
        let result = e.execute("track.move_to_new_basic_folder", &json!({"name": "Music"})).unwrap();
        let folder = TrackId(result["folder"].as_u64().unwrap());
        assert!(result["bus"].is_null());
        assert_eq!(e.session().busses, before.busses);
        assert!(!matches!(e.session().track(folder).unwrap().mixer.input, Route::Bus(_)));
        for open in [false, true] {
            e.execute("track.folder_toggle", &json!({"track": folder, "open": open})).unwrap();
            for track in [main, routed] {
                let after = e.session().track(track).unwrap();
                assert_eq!(after.folder, Some(folder));
                assert_eq!(after.mixer, before.track(track).unwrap().mixer);
                assert_eq!(after.clips(), before.track(track).unwrap().clips());
            }
            assert_eq!(render(e.session()), expected);
        }
    }

    #[test]
    fn numbered_track_rename_keeps_routes_and_clips_and_undoes_once() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"rows": [{"name": "Voice"}, {"name": "Room 007"}, {"name": "Double"}]})).unwrap();
        let session = e.session_mut();
        let voice = session.track_by_name("Voice").unwrap().id;
        let double = session.track_by_name("Double").unwrap().id;
        let bus = session.add_bus("Print", ChannelFormat::Mono);
        let audio = soundcraft_model::Clip::audio(session.new_clip_id(), "Raw take", soundcraft_model::SourceId(1), 20, 80, 120);
        let source = session.track_mut(voice).unwrap();
        source.mixer.output = Route::Bus(bus);
        source.playlist_mut().unwrap().clips.push(audio);
        session.track_mut(double).unwrap().mixer.input = Route::Bus(bus);
        session.edit.selected_tracks = vec![double, voice];
        let before = e.session_arc();
        let history = e.undo_history().len();
        let revision = e.revision;

        assert!(e.execute("track.rename_batch", &json!({"base": "Room", "start": 7, "digits": 3})).is_err());
        assert!(std::sync::Arc::ptr_eq(&before, &e.session_arc()));
        assert_eq!(e.revision, revision);
        assert_eq!(e.undo_history().len(), history);

        let preview = crate::track_names::numbered(e.session(), &[double, voice], "Dialogue", 7, 3).unwrap();
        let result = e.execute("track.rename_batch", &json!({"base": "Dialogue", "start": 7, "digits": 3})).unwrap();
        assert_eq!(result["renames"], json!(preview));
        assert_eq!(e.undo_history().len(), history + 1);
        assert_eq!(e.session().edit.selected_tracks, [double, voice]);
        for (id, name) in [(voice, "Dialogue 007"), (double, "Dialogue 008")] {
            let mut expected = before.track(id).unwrap().clone();
            expected.name = name.into();
            assert_eq!(e.session().track(id), Some(&expected));
        }
        assert_eq!(before.busses, e.session().busses);
        assert_eq!(before.tracks[1], e.session().tracks[1]);
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());
    }

    #[test]
    fn empty_folder_owns_a_unique_bus_and_renames_it() {
        let mut e = crate::demo::demo_engine();
        let first = e.execute("track.new", &json!({"kind": "folder", "name": "Guitars"})).unwrap();
        let second = e.execute("track.new", &json!({"kind": "folder", "name": "Vocals"})).unwrap();
        let first = TrackId(first["tracks"][0].as_u64().unwrap());
        let second = TrackId(second["tracks"][0].as_u64().unwrap());
        let first_bus = match e.session().track(first).unwrap().mixer.input {
            Route::Bus(bus) => bus,
            _ => panic!("folder did not receive a bus"),
        };
        let second_bus = match e.session().track(second).unwrap().mixer.input {
            Route::Bus(bus) => bus,
            _ => panic!("folder did not receive a bus"),
        };
        assert_ne!(first_bus, second_bus);
        e.session_mut().add_bus("Percussion Bus", ChannelFormat::Stereo);
        e.execute("track.rename", &json!({"track": first.0, "name": "Percussion"})).unwrap();
        let renamed = e.session().busses.iter().find(|bus| bus.id == first_bus).unwrap();
        assert_eq!(renamed.name, "Percussion Bus 2");
    }

    #[test]
    fn tracks_can_move_between_nested_folders_and_leave() {
        let mut e = crate::demo::demo_engine();
        let outer = e.execute("track.new", &json!({"kind": "folder", "name": "Band"})).unwrap();
        let inner = e.execute("track.new", &json!({"kind": "folder", "name": "Drums"})).unwrap();
        let outer = TrackId(outer["tracks"][0].as_u64().unwrap());
        let inner = TrackId(inner["tracks"][0].as_u64().unwrap());

        e.execute("track.move_to_folder", &json!({"tracks": ["Kick"], "folder": inner.0})).unwrap();
        e.execute("track.move_to_folder", &json!({"tracks": [inner.0], "folder": outer.0})).unwrap();
        let inner_bus = match e.session().track(inner).unwrap().mixer.input {
            Route::Bus(bus) => bus,
            _ => panic!("folder did not receive a bus"),
        };
        let outer_bus = match e.session().track(outer).unwrap().mixer.input {
            Route::Bus(bus) => bus,
            _ => panic!("folder did not receive a bus"),
        };
        assert!(e.execute("track.move_to_folder", &json!({"tracks": [outer.0], "folder": inner.0})).is_err());

        let kick = e.session().track_by_name("Kick").unwrap();
        assert_eq!(kick.folder, Some(inner));
        assert_eq!(kick.mixer.output, e.session().track(inner).unwrap().mixer.input);
        assert_eq!(e.session().track_index(outer).unwrap() + 1, e.session().track_index(inner).unwrap());
        assert_eq!(e.session().track_index(inner).unwrap() + 1, e.session().track_index(kick.id).unwrap());

        e.execute("track.remove_from_folder", &json!({"tracks": ["Kick"]})).unwrap();
        let kick = e.session().track_by_name("Kick").unwrap();
        assert_eq!(kick.folder, Some(outer));
        assert_eq!(kick.mixer.output, e.session().track(outer).unwrap().mixer.input);

        e.execute("track.move_to_folder", &json!({"tracks": ["Kick"], "folder": inner.0})).unwrap();
        e.execute("track.remove_from_folder", &json!({"tracks": [inner.0]})).unwrap();
        let inner_track = e.session().track(inner).unwrap();
        let kick = e.session().track_by_name("Kick").unwrap();
        assert_eq!(inner_track.folder, None);
        assert_eq!(inner_track.mixer.output, Route::Main);
        assert_eq!(kick.folder, Some(inner));
        assert_eq!(e.session().track_index(inner).unwrap() + 1, e.session().track_index(kick.id).unwrap());

        e.execute("track.delete", &json!({"tracks": [inner.0]})).unwrap();
        let kick = e.session().track_by_name("Kick").unwrap();
        assert_eq!(kick.folder, None);
        assert_eq!(kick.mixer.output, Route::Main);
        assert!(e.session().bus(inner_bus).is_none(), "the deleted folder's owned bus must be removed");
        assert!(e.session().bus(outer_bus).is_some(), "the surviving parent folder's bus must remain");
    }

    #[test]
    fn showing_only_group_tracks_preserves_routing_selection_and_audio() {
        use soundcraft_model::{Clip, FileFormat};

        let mut e = Engine::default();
        e.execute("track.new", &json!({"rows": [{"kind": "folder", "name": "Band"}, {"name": "Lead"}, {"name": "Drums"}, {"name": "Room"}]}))
            .unwrap();
        e.execute("track.move_to_folder", &json!({"folder": "Band", "track": "Lead"})).unwrap();
        e.execute("track.folder_toggle", &json!({"track": "Band", "open": false})).unwrap();
        e.execute("track.hide", &json!({"track": "Lead", "hidden": true})).unwrap();
        e.execute("track.group", &json!({"name": "Live", "tracks": ["Lead", "Drums"]})).unwrap();
        e.execute("track.group_toggle", &json!({"group": "Live"})).unwrap();
        e.execute("edit.select", &json!({"track": "Room"})).unwrap();

        let frames = 128;
        let s = e.session_mut();
        s.edit.click = false;
        let rate = s.sample_rate.hz();
        let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; frames]] };
        let source = crate::io::add_source(s, "Signal.wav", buffer, None, FileFormat::Wav);
        for name in ["Lead", "Drums", "Room"] {
            let clip = Clip::audio(s.new_clip_id(), name, source, 0, 0, frames as i64);
            let id = s.track_by_name(name).unwrap().id;
            s.track_mut(id).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        let render = |s: &Session| {
            let mut mix = soundcraft_mix::MixEngine::new(rate as f32, frames);
            let mut output = vec![vec![0.0; frames]; 2];
            mix.render(s, 0, frames, &mut output);
            output
        };
        let before = e.session_arc();
        let expected = render(&before);
        assert!(expected[0].iter().any(|sample| *sample > 0.0));
        let undo = e.undo_history().len();
        e.execute("track.group_show_only", &json!({"group": "Live"})).unwrap();
        let s = e.session();
        let visible = s.tracks.iter().filter(|track| s.track_shown(track)).map(|track| track.name.as_str()).collect::<Vec<_>>();
        assert_eq!(visible, ["Band", "Lead", "Drums"]);
        assert_eq!(s.groups, before.groups);
        assert_eq!(s.edit.selected_tracks, before.edit.selected_tracks);
        assert_eq!(render(s), expected);
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert!(e.session().track_by_name("Lead").unwrap().hidden);
        assert!(!e.session().track_by_name("Band").unwrap().folder_open);
        assert!(!e.session().track_by_name("Room").unwrap().hidden);
    }

    #[test]
    fn duplicate_group_preserves_inactive_state_and_custom_attributes_independently() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"rows": [{"name": "Kick"}, {"name": "Snare"}, {"name": "Room"}]})).unwrap();
        let result = e.execute("track.group", &json!({"tracks": ["Snare", "Kick"], "name": "Rhythm", "edit": false})).unwrap();
        let original_id = GroupId(result["group"].as_u64().unwrap());
        e.execute("track.group_toggle", &json!({"group": original_id})).unwrap();
        e.execute("track.group", &json!({"track": "Room", "name": "Rhythm Copy"})).unwrap();
        let original = e.session_mut().groups.iter_mut().find(|group| group.id == original_id).unwrap();
        original.attributes = vec!["pan".into(), "volume".into()];
        original.color = [15, 90, 130];
        let original = original.clone();
        let undo = e.undo_history().len();

        let result = e.execute("track.group_duplicate", &json!({"group": "Rhythm"})).unwrap();
        let id = GroupId(result["group"].as_u64().unwrap());
        let copy = e.session().group(id).unwrap();
        assert_eq!(copy.name, "Rhythm Copy 2");
        assert_ne!(copy.id, original.id);
        assert_ne!(copy.letter, original.letter);
        assert_eq!(copy, &Group { id, letter: copy.letter, name: copy.name.clone(), ..original.clone() });
        assert_eq!(e.undo_history().len(), undo + 1);
        e.run("edit.undo").unwrap();
        assert!(e.session().group(id).is_none());
        e.run("edit.redo").unwrap();

        e.execute("track.group_modify", &json!({"group": id, "tracks": ["Room"], "name": "Room Subset", "edit": true, "mix": false})).unwrap();
        e.execute("track.group_toggle", &json!({"group": id})).unwrap();
        assert_eq!(e.session().group(original.id), Some(&original));
        let copy = e.session().group(id).unwrap();
        assert!(copy.edit && copy.active && !copy.mix);
        assert_eq!(copy.members, [e.session().track_by_name("Room").unwrap().id]);
    }

    #[test]
    fn sorting_tracks_moves_subtrees_and_preserves_routes_and_selection() {
        let mut e = Engine::default();
        e.execute(
            "track.new",
            &json!({"rows": [
                {"kind": "folder", "name": "Band"}, {"kind": "folder", "name": "Keys"},
                {"kind": "aux", "name": "a Return"}, {"name": "z Guitar"}, {"name": "Lead"}, {"name": "a Bass"}
            ]}),
        )
        .unwrap();
        e.execute("track.move_to_folder", &json!({"folder": "Band", "tracks": ["Keys", "z Guitar", "a Bass"]})).unwrap();
        e.execute("track.move_to_folder", &json!({"folder": "Keys", "track": "Lead"})).unwrap();
        e.execute("track.hide", &json!({"track": "a Bass", "hidden": true})).unwrap();
        e.execute("edit.select", &json!({"tracks": ["Lead", "a Return"]})).unwrap();
        let before = e.session().clone();
        let undo = e.undo_history().len();
        let names = |e: &Engine| e.session().tracks.iter().map(|track| track.name.clone()).collect::<Vec<_>>();
        assert!(e.execute("track.sort", &json!({"by": "channels"})).is_err());
        assert_eq!(e.undo_history().len(), undo);
        e.execute("track.sort", &json!({"by": "name"})).unwrap();
        assert_eq!(names(&e), ["a Return", "Band", "a Bass", "Keys", "Lead", "z Guitar"]);
        e.execute("track.sort", &json!({"by": "name"})).unwrap();
        assert_eq!(e.undo_history().len(), undo + 1);
        e.execute("track.sort", &json!({"by": "type"})).unwrap();
        assert_eq!(names(&e), ["a Return", "Band", "a Bass", "z Guitar", "Keys", "Lead"]);
        let s = e.session();
        for track in &s.tracks {
            let old = before.track(track.id).unwrap();
            assert_eq!(track.folder, old.folder);
            assert_eq!(track.mixer.input, old.mixer.input);
            assert_eq!(track.mixer.output, old.mixer.output);
            assert_eq!(track.hidden, old.hidden);
        }
        assert_eq!(s.edit.selected_tracks, before.edit.selected_tracks);
        e.run("edit.undo").unwrap();
        assert_eq!(names(&e), ["a Return", "Band", "a Bass", "Keys", "Lead", "z Guitar"]);
    }

    #[test]
    fn deleting_folder_members_removes_each_descendant_once_and_keeps_siblings() {
        let mut e = crate::demo::demo_engine();
        for name in ["Band", "Drums", "Percussion"] {
            e.execute("track.new", &json!({"kind": "folder", "name": name})).unwrap();
        }
        for (tracks, folder) in [(vec!["Drums", "Bass"], "Band"), (vec!["Percussion"], "Drums"), (vec!["Kick"], "Percussion")] {
            e.execute("track.move_to_folder", &json!({"tracks": tracks, "folder": folder})).unwrap();
        }
        let kick_clip = e.session().track_by_name("Kick").unwrap().clips()[0].id;
        let snare_clip = e.session().track_by_name("Snare").unwrap().clips()[0].id;
        e.session_mut().edit.selected_clips = vec![kick_clip, snare_clip];
        let undo = e.undo_history().len();
        let result = e.execute("track.delete", &json!({"tracks": ["Drums", "Kick"], "include_members": "true"}));
        assert!(result.is_err());
        assert_eq!(e.undo_history().len(), undo);

        let result = e.execute("track.delete", &json!({"tracks": ["Drums", "Kick"], "include_members": true})).unwrap();
        assert_eq!(result["deleted"], 3);
        let s = e.session();
        assert!(s.track_by_name("Drums").is_none());
        assert!(s.track_by_name("Percussion").is_none());
        assert!(s.track_by_name("Kick").is_none());
        let bass = s.track_by_name("Bass").unwrap();
        let band = s.track_by_name("Band").unwrap();
        assert_eq!(bass.folder, Some(band.id));
        assert_eq!(bass.mixer.output, band.mixer.input);
        assert_eq!(s.edit.selected_clips, [snare_clip]);
        assert_eq!(e.undo_history().len(), undo + 1);
        e.run("edit.undo").unwrap();
        assert_eq!(e.session().track_by_name("Kick").unwrap().clips()[0].id, kick_clip);
        assert_eq!(e.session().edit.selected_clips, [kick_clip, snare_clip]);
    }

    #[test]
    fn deleting_a_folder_keeps_a_bus_other_tracks_still_use() {
        let mut e = crate::demo::demo_engine();
        // #914: the demo session's Verb bus is shared: an aux takes it as its input
        // and several tracks send to it. Point a new folder's input at it, the way
        // `track.input` or a session file can, then delete the folder.
        let verb = e.session().bus_by_name("Verb").unwrap().id;
        let folder = e.execute("track.new", &json!({"kind": "folder", "name": "Shared"})).unwrap();
        let folder = TrackId(folder["tracks"][0].as_u64().unwrap());
        e.execute("track.input", &json!({"tracks": [folder.0], "input": "Verb"})).unwrap();
        assert_eq!(e.session().track(folder).unwrap().mixer.input, Route::Bus(verb));
        e.execute("track.delete", &json!({"tracks": [folder.0]})).unwrap();
        assert!(e.session().track(folder).is_none(), "the folder itself is deleted");
        assert!(e.session().bus(verb).is_some(), "a bus other tracks route through must survive");
        let aux = e.session().track_by_name("Verb").unwrap();
        assert_eq!(aux.mixer.input, Route::Bus(verb), "the aux input must keep the bus");
        let snare = e.session().track_by_name("Snare").unwrap();
        assert!(snare.mixer.sends.iter().flatten().any(|send| send.target == Route::Bus(verb)), "sends to the shared bus must survive");
    }

    #[test]
    fn layout_options_drive_pinned_height_and_type_colours() {
        let mut e = Engine::default();
        let report = e
            .execute(
                "view.layout_options",
                &json!({"pinned_height":"large","track_color_rule":"type","clip_color_rule":"source","wheel_snap":true,"fast_nav_latch":true,"fast_nav_speed":250}),
            )
            .unwrap();
        assert_eq!((report["pinned_height"].as_str(), report["fast_nav_speed"].as_f64()), (Some("large"), Some(250.0)));
        assert!(e.execute("view.layout_options", &json!({"fast_nav_speed": 900})).is_err());

        let audio = TrackId(e.execute("track.new", &json!({"name":"A","kind":"audio"})).unwrap()["tracks"][0].as_u64().unwrap());
        let midi = TrackId(e.execute("track.new", &json!({"name":"M","kind":"midi"})).unwrap()["tracks"][0].as_u64().unwrap());
        let (a, m) = (e.session().track(audio).unwrap().color, e.session().track(midi).unwrap().color);
        assert_ne!(a, m, "tracks of different types take different automatic colours");
        let other = TrackId(e.execute("track.new", &json!({"name":"B","kind":"audio"})).unwrap()["tracks"][0].as_u64().unwrap());
        assert_eq!(e.session().track(other).unwrap().color, a, "tracks of one type share the rule's colour");
        e.execute("track.color", &json!({"tracks":[audio],"color":[1,2,3]})).unwrap();
        assert_eq!(e.session().track(audio).unwrap().color, [1, 2, 3], "a custom colour is retained");
    }

    #[test]
    fn heights_take_points_and_step_through_the_presets() {
        let mut e = crate::demo::demo_engine();
        let height = |e: &Engine, name: &str| e.session().track_by_name(name).map(|t| t.height);
        e.execute("track.height", &json!({"tracks": ["Kick"], "height": 57})).unwrap();
        assert_eq!(height(&e, "Kick"), Some(TrackHeight::Custom(57)));
        e.execute("track.height_up", &json!({"tracks": ["Kick", "Snare"]})).unwrap();
        assert_eq!((height(&e, "Kick"), height(&e, "Snare")), (Some(TrackHeight::Medium), Some(TrackHeight::Large)));
        e.execute("track.height", &json!({"tracks": ["Kick"], "height": "extreme"})).unwrap();
        let steps = e.undo_history().len();
        assert_eq!(e.execute("track.height_up", &json!({"tracks": ["Kick"]})).unwrap()["changed"], 0);
        assert_eq!(e.undo_history().len(), steps);
        e.execute("track.height_down", &json!({"tracks": ["Kick"]})).unwrap();
        assert_eq!(height(&e, "Kick"), Some(TrackHeight::Jumbo));
    }

    #[test]
    fn removing_one_vca_member_can_preserve_its_rendered_level_and_mute() {
        use soundcraft_model::{AutoParam, Clip, FileFormat};
        use soundcraft_time::Range;
        let mut s = Session::default();
        s.edit.click = false;
        let frames = 512;
        let rate = s.sample_rate.hz();
        let tone = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.125; frames]] };
        let source = crate::io::add_source(&mut s, "Signal.wav", tone, None, FileFormat::Wav);
        let master = s.add_track(TrackKind::Vca, ChannelFormat::Mono, Some("Level"));
        let leaving = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Leaving"));
        let remaining = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Remaining"));
        for (index, track) in [leaving, remaining].into_iter().enumerate() {
            let clip = Clip::audio(s.new_clip_id(), "Signal", source, 0, 0, frames as i64);
            let member = s.track_mut(track).unwrap();
            member.playlist_mut().unwrap().clips.push(clip);
            member.mixer.vca = Some(master.0);
            member.lane_mut(&AutoParam::Volume).set_point(0, -6.0 - index as f32);
            member.lane_mut(&AutoParam::Volume).set_point(400, -9.0 - index as f32);
        }
        let controller = s.track_mut(master).unwrap();
        controller.lane_mut(&AutoParam::Volume).set_point(0, -3.0);
        controller.lane_mut(&AutoParam::Volume).set_point(500, 3.0);
        for (at, value) in [(0, 0.0), (100, 1.0), (200, 0.0)] {
            controller.lane_mut(&AutoParam::Mute).set_point(at, value);
        }
        let render = |s: &Session, track: TrackId| {
            let mut s = s.clone();
            s.tracks.retain(|t| t.id == track || t.id == master);
            soundcraft_mix::render_range(&s, Range::new(0, frames as i64), 64).remove(0)
        };
        let original = render(&s, leaving);
        let other = render(&s, remaining);
        assert!(original[100..200].iter().all(|sample| *sample == 0.0));
        assert!((original[0] - original[400]).abs() > 0.005);
        let other_lanes = s.track(remaining).unwrap().automation.clone();
        let controller_lanes = s.track(master).unwrap().automation.clone();
        let original_lanes = s.track(leaving).unwrap().automation.clone();
        let mut e = Engine::new(s);

        assert!(e.execute("track.vca", &json!({"track": leaving.0, "vca": master.0, "preserve_automation": true})).is_err());
        assert!(e.undo_history().is_empty());
        e.execute("track.vca", &json!({"track": leaving.0, "vca": null, "preserve_automation": true})).unwrap();
        let s = e.session();
        assert_eq!(s.track(leaving).unwrap().mixer.vca, None);
        assert_eq!(s.track(remaining).unwrap().mixer.vca, Some(master.0));
        assert_eq!(s.track(remaining).unwrap().automation, other_lanes);
        assert_eq!(s.track(master).unwrap().automation, controller_lanes);
        let detached = render(s, leaving);
        assert!(detached.iter().zip(&original).all(|(a, b)| (a - b).abs() < 1e-6));
        assert_eq!(render(s, remaining), other);
        assert_eq!(e.undo_history().len(), 1);
        assert!(e.undo());
        assert_eq!(e.session().track(leaving).unwrap().mixer.vca, Some(master.0));
        assert_eq!(e.session().track(leaving).unwrap().automation, original_lanes);
        assert_eq!(render(e.session(), leaving), original);
        assert!(e.redo());
        e.session_mut().track_mut(master).unwrap().mixer.mute = true;
        assert_eq!(render(e.session(), leaving), detached);
        assert!(render(e.session(), remaining).iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn vca_null_clears_the_assignment() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"name": "Member"})).unwrap();
        e.execute("track.new", &json!({"kind": "vca", "name": "Master"})).unwrap();
        let (member, master) = (e.session().tracks[0].id, e.session().tracks[1].id);
        let vca = |e: &Engine| e.session().track(member).unwrap().mixer.vca;
        e.execute("track.vca", &json!({"tracks": [member.0], "vca": master.0})).unwrap();
        assert_eq!(vca(&e), Some(master.0));
        // #237: null is documented as "no VCA"; anything else that is not a VCA is still an error.
        for invalid in [json!(true), json!(999), json!("Missing"), json!(member.0)] {
            assert!(e.execute("track.vca", &json!({"tracks": [member.0], "vca": invalid})).is_err());
            assert_eq!(vca(&e), Some(master.0));
        }
        e.execute("track.vca", &json!({"tracks": [member.0], "vca": null})).unwrap();
        assert_eq!(vca(&e), None);
        assert!(e.undo());
        assert_eq!(vca(&e), Some(master.0));
    }

    #[test]
    fn a_deleted_tracks_playlists_survive_reopen_and_reassign_to_another_track() {
        use craft_audio::AudioBuffer;
        use soundcraft_model::{Clip, ClipContent, SourceAudio, SourceId};
        use std::sync::Arc;

        let dir = std::env::temp_dir().join(format!("soundcraft-retained-playlists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Kept.scraft");
        let mut e = Engine::default();
        e.execute("track.new", &json!({"name":"Take","format":"mono"})).unwrap();
        e.execute("track.new", &json!({"name":"Target","format":"mono"})).unwrap();
        let take = e.session().track_by_name("Take").unwrap().id;
        let target = e.session().track_by_name("Target").unwrap().id;
        e.execute("mix.volume", &json!({"track":target,"db":-6.0})).unwrap();
        e.session_mut().pool.insert(SourceId(7), Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 1_024]] })));
        let clip = Clip::audio(e.session_mut().new_clip_id(), "Kept Take", SourceId(7), 32, 480, 960);
        let clip_id = clip.id;
        e.session_mut().track_mut(take).unwrap().playlist_mut().unwrap().clips.push(clip);
        e.session_mut().edit.selected_tracks.push(take);
        e.session_mut().edit.selected_clips.push(clip_id);

        e.execute("track.delete_keep_playlists", &json!({"tracks":[take]})).unwrap();
        let kept = e.session().track(take).unwrap();
        assert!(kept.hidden && kept.inactive, "the deleted track is retained but not shown or audible");
        assert!(e.session().edit.flag(&format!("track.retained.{}", take.0)));
        assert!(!e.session().edit.selected_tracks.contains(&take), "the retained track is no longer selected");
        assert_eq!(e.execute("track.retained_playlists", &json!({})).unwrap()["tracks"][0]["playlists"][0]["clips"], 1);

        let mut reopened = Engine::default();
        crate::io::save_session(&mut e, path.to_str().unwrap()).unwrap();
        crate::io::open_session(&mut reopened, &path).unwrap();
        let kept = reopened.session().track(take).unwrap();
        assert!(kept.hidden && kept.inactive, "the retained playlists survive reopen");

        let before = reopened.session().track(target).unwrap().mixer.clone();
        reopened.execute("track.reassign_playlist", &json!({"from":take,"to":target})).unwrap();
        assert!(reopened.session().track(take).is_none(), "reassigning does not resurrect the deleted track");
        let target = reopened.session().track(target).unwrap();
        assert_eq!(target.mixer.volume_db, before.volume_db);
        assert_eq!(target.mixer.output, before.output);
        let moved = target.clips().last().unwrap();
        assert_eq!((moved.start, moved.length), (480, 960));
        assert_eq!(moved.content, ClipContent::Audio { source: SourceId(7), offset: 32 });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_instrument_track_validates_the_instrument_id() {
        let mut e = Engine::default();
        assert!(e.execute("track.new", &json!({"kind": "instrument", "instrument": "no.such.plugin"})).is_err());
        assert_eq!(e.session().tracks.len(), 0);
        assert!(e.execute("track.new", &json!({"kind": "instrument", "instrument": "eq_7band"})).is_err());
        assert_eq!(e.session().tracks.len(), 0);
        // An explicit non-string is malformed, not a request for the default.
        assert!(e.execute("track.new", &json!({"kind": "instrument", "instrument": 42})).is_err());
        assert_eq!(e.session().tracks.len(), 0);
        // In a batch, a malformed second row rolls the first row back too.
        let batch = json!({"rows": [
            {"kind": "instrument", "instrument": "drum_synth"},
            {"kind": "instrument", "instrument": 42},
        ]});
        assert!(e.execute("track.new", &batch).is_err());
        assert_eq!(e.session().tracks.len(), 0);
        // Omitted still asks for the default instrument.
        let r = e.execute("track.new", &json!({"kind": "instrument"})).unwrap();
        let id = TrackId(r["tracks"][0].as_u64().unwrap());
        assert_eq!(e.session().track(id).unwrap().instrument.as_ref().unwrap().plugin, "subtractive_synth");
        let r = e.execute("track.new", &json!({"kind": "instrument", "instrument": "drum_synth"})).unwrap();
        let id = TrackId(r["tracks"][0].as_u64().unwrap());
        assert_eq!(e.session().track(id).unwrap().instrument.as_ref().unwrap().plugin, "drum_synth");
    }
}
