//! Edit menu commands.
use super::{
    CommandSpec, always, bad, bool_or, can_redo, can_undo, clip_id, clip_ids_param, f32_or, has_clipboard, has_range, has_selection, has_tracks,
    i64_or, position_param, range_param, str_param, track_param, tracks_param, tracks_required,
};
use soundcraft_time::Samples;

use super::more_util::toggle_flag;
use crate::edit as ops;
use crate::{Clipboard, Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{AutomationPoint, Clip, ClipContent, ClipId, EditMode, Fade, FadeShape, Session, TrackId};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "edit.undo", "Undo", ["Edit"], Some("Cmd+Z"), "{}", can_undo, |e, _| Ok(json!({"undone": e.undo()}))),
        cmd!(noundo "edit.redo", "Redo", ["Edit"], Some("Cmd+Shift+Z"), "{steps?: 1}", can_redo, redo_steps),
        cmd!(noundo "edit.clear_history", "Clear Undo History", [], None, "{}", always, |e, _| Ok(json!({"cleared": e.clear_history()}))),
        cmd!(noundo "edit.restore_last_selection", "Restore Last Selection", ["Edit"], Some("Cmd+Alt+Z"), "{}", has_last_selection, restore_selection),
        cmd!("edit.cut", "Cut", ["Edit"], Some("Cmd+X"), "{tracks?, start?, end?}", has_range, |e, p| cut_copy(e, p, true, "edit.cut")),
        cmd!(noundo "edit.copy", "Copy", ["Edit"], Some("Cmd+C"), "{tracks?, start?, end?}", has_range, |e, p| cut_copy(e, p, false, "edit.copy")),
        cmd!("edit.paste", "Paste", ["Edit"], Some("Cmd+V"), "{tracks?, at?}", has_clipboard, paste),
        cmd!(
            "edit.clear",
            "Clear",
            ["Edit"],
            Some("Cmd+B"),
            "{tracks?, start?, end?} — ranges on closed folder overviews clear their visible member material",
            has_range,
            clear
        ),
        cmd!(
            "edit.clear_front_layer",
            "Clear Front Layer",
            ["Edit"],
            None,
            "{track?, tracks?, start?, end?}",
            has_layer_clear_range,
            clear_front_layer
        ),
        cmd!("edit.delete_clip_keep_selection", "Delete Clip and Keep Selection", [], None, "{clip: id}", always, delete_clip_keep_selection),
        cmd!(
            "clip.repair_sample",
            "Repair Sample",
            ["Clip"],
            None,
            "{clip|clips?, channel?: 0..source channels, sample: source frame, value?: -1..1 (default: neighbouring average)}",
            always,
            repair_sample
        ),
        cmd!("clip.clear_sample_repairs", "Clear Sample Repairs", ["Clip"], None, "{clip|clips?}", always, clear_sample_repairs),
        cmd!("edit.cut_clip_gain", "Clip Gain", ["Edit", "Cut Special"], Some("Cmd+Ctrl+X"), "{tracks?, start?, end?}", has_range, |e, p| {
            super::edit_more::copy_clip_gain(e, p)?;
            reset_clip_gain(e, p, "edit.cut_clip_gain")
        }),
        cmd!("edit.clear_clip_gain", "Clip Gain", ["Edit", "Clear Special"], Some("Cmd+Ctrl+B"), "{tracks?, start?, end?}", has_range, |e, p| {
            reset_clip_gain(e, p, "edit.clear_clip_gain")
        }),
        cmd!("edit.cut_all_automation", "All Automation", ["Edit", "Cut Special"], None, "{tracks?, start?, end?}", has_range, |e, p| {
            super::edit_more::cut_all_automation(e, p)
        }),
        cmd!("edit.clear_all_automation", "All Automation", ["Edit", "Clear Special"], None, "{}", has_range, |e, p| clear_automation(e, p, None)),
        cmd!("edit.clear_pan_automation", "Pan Automation", ["Edit", "Clear Special"], None, "{}", has_range, |e, p| clear_automation(
            e,
            p,
            Some("pan")
        )),
        cmd!("edit.clear_plugin_automation", "Plugin Automation", ["Edit", "Clear Special"], None, "{}", has_range, |e, p| clear_automation(
            e,
            p,
            Some("plugin")
        )),
        cmd!(
            "edit.paste_repeat_to_fill",
            "Repeat to Fill Selection",
            ["Edit", "Paste Special"],
            Some("Cmd+Alt+V"),
            "{tracks?, start?, end?} — repeats clips or automation-only clipboard data",
            has_clipboard,
            repeat_to_fill
        ),
        cmd!(noundo "edit.select_all", "Select All", ["Edit"], Some("Cmd+A"), "{}", always, select_all),
        cmd!(noundo "edit.select_visible_material", "Select All Visible Track Material", [], None, "{}", always, select_visible_material),
        cmd!(noundo "edit.select", "Set Edit Selection", [], None, "{tracks?: [id|name], start?, end?, clips?: [id], sources?: [id] (Clip List files), origin_track?: id|name (timeline gesture origin), exact?: bool (ignore edit groups)}", always, select),
        cmd!(noundo "edit.select_timeline", "Set Timeline Selection", [], None, "{start: position, end: position}", always, |e, p| {
            let start = position_param(e, "edit.select_timeline", p, "start")?.ok_or_else(|| bad("edit.select_timeline", "`start` required"))?;
            let end = position_param(e, "edit.select_timeline", p, "end")?.ok_or_else(|| bad("edit.select_timeline", "`end` required"))?;
            let range = soundcraft_time::Range::new(start.max(0), end.max(0));
            if e.session().edit.link_timeline_edit {
                return select_with_picture_snap(e, &json!({"start": range.start, "end": range.end}), false);
            }
            if e.session().edit.timeline_selection != range {
                e.session_mut().edit.timeline_selection = range;
            }
            Ok(json!({"selection": range}))
        }),
        cmd!(noundo "edit.capture_selection_start", "Mark Edit Start at Playhead", ["Edit", "Selection"], None, "{}", playing, |e, _| capture_selection_edge(e, true)),
        cmd!(noundo "edit.capture_selection_end", "Mark Edit End at Playhead", ["Edit", "Selection"], None, "{}", playing, |e, _| capture_selection_edge(e, false)),
        cmd!(noundo "edit.select_contained_clips", "Select Clips Inside Edit Range", ["Edit", "Selection"], None, "{}", has_range, |e, _| range_to_clips(e, false)),
        cmd!(noundo "edit.select_overlapping_clips", "Select Clips Overlapping Edit Range", ["Edit", "Selection"], None, "{}", has_range, |e, _| range_to_clips(e, true)),
        cmd!(noundo "edit.clips_to_range", "Convert Selected Clips to Edit Range", ["Edit", "Selection"], None, "{}", has_selected_clips, clips_to_range),
        cmd!(noundo "edit.select_none", "Deselect All", [], None, "{}", always, |e, _| {
            let s = e.session_mut();
            s.edit.selected_tracks.clear();
            s.edit.selected_clips.clear();
            s.edit.selected_sources.clear();
            s.edit.selection.end = s.edit.selection.start;
            Ok(json!({}))
        }),
        cmd!(noundo "edit.selection_to_timeline", "Change Timeline to Match Edit", ["Edit", "Selection"], Some("Alt+Shift+5"), "{}", always, |e, _| {
            let s = e.session_mut();
            s.edit.timeline_selection = s.edit.selection;
            Ok(json!({}))
        }),
        cmd!(noundo "edit.timeline_to_selection", "Change Edit to Match Timeline", ["Edit", "Selection"], Some("Alt+Shift+6"), "{}", always, |e, _| {
            let s = e.session_mut();
            s.edit.selection = s.edit.timeline_selection;
            Ok(json!({}))
        }),
        cmd!(noundo "edit.copy_edit_start_to_timeline", "Edit Start to Timeline", ["Edit", "Selection", "Copy Range Endpoint"], None, "{}", unlinked_ranges, |e, _| copy_endpoint(e, true, true)),
        cmd!(noundo "edit.copy_edit_end_to_timeline", "Edit End to Timeline", ["Edit", "Selection", "Copy Range Endpoint"], None, "{}", unlinked_ranges, |e, _| copy_endpoint(e, true, false)),
        cmd!(noundo "edit.copy_timeline_start_to_edit", "Timeline Start to Edit", ["Edit", "Selection", "Copy Range Endpoint"], None, "{}", unlinked_ranges, |e, _| copy_endpoint(e, false, true)),
        cmd!(noundo "edit.copy_timeline_end_to_edit", "Timeline End to Edit", ["Edit", "Selection", "Copy Range Endpoint"], None, "{}", unlinked_ranges, |e, _| copy_endpoint(e, false, false)),
        cmd!(noundo "edit.move_selection_left", "Move Edit Left", ["Edit", "Selection"], Some("Cmd+Alt+L"), "{}", always, |e, _| shift_selection(e, -1)),
        cmd!(noundo "edit.move_selection_right", "Move Edit Right", ["Edit", "Selection"], Some("Cmd+Alt+'"), "{}", always, |e, _| shift_selection(e, 1)),
        cmd!(noundo "edit.halve_selection", "Halve Edit", ["Edit", "Selection"], None, "{}", always, |e, _| scale_selection(e, 0.5)),
        cmd!(noundo "edit.double_selection", "Double Edit", ["Edit", "Selection"], None, "{}", always, |e, _| scale_selection(e, 2.0)),
        cmd!(noundo "edit.move_selection_up", "Move Edit Selection Up", ["Edit", "Selection"], None, "{}", has_tracks, |e, _| move_selection_track(e, -1)),
        cmd!(noundo "edit.move_selection_down", "Move Edit Selection Down", ["Edit", "Selection"], None, "{}", has_tracks, |e, _| move_selection_track(e, 1)),
        cmd!(noundo "edit.extend_selection_up", "Extend Edit Up", ["Edit", "Selection"], Some("Ctrl+Shift+P"), "{}", has_tracks, |e, _| extend_tracks(e, -1)),
        cmd!(noundo "edit.extend_selection_down", "Extend Edit Down", ["Edit", "Selection"], Some("Ctrl+Shift+;"), "{}", has_tracks, |e, _| extend_tracks(e, 1)),
        cmd!(noundo "edit.remove_selection_top", "Remove Edit from Top", ["Edit", "Selection"], None, "{}", has_tracks, |e, _| {
            let s = e.session_mut();
            if !s.edit.selected_tracks.is_empty() {
                s.edit.selected_tracks.remove(0);
            }
            Ok(json!({}))
        }),
        cmd!(noundo "edit.remove_selection_bottom", "Remove Edit from Bottom", ["Edit", "Selection"], None, "{}", has_tracks, |e, _| {
            e.session_mut().edit.selected_tracks.pop();
            Ok(json!({}))
        }),
        cmd!("edit.duplicate", "Duplicate", ["Edit"], Some("Cmd+D"), "{tracks?, start?, end?}", has_range, duplicate),
        cmd!("edit.repeat", "Repeat...", ["Edit"], Some("Alt+R"), "{count: n}", has_range, repeat),
        cmd!("edit.shift", "Shift...", ["Edit"], Some("Alt+H"), "{by: samples|{seconds}, later?: bool}", has_range, shift),
        cmd!("edit.insert_silence", "Insert Silence", ["Edit"], Some("Cmd+Shift+E"), "{tracks?, start?, end?}", has_range, insert_silence),
        cmd!(
            "edit.separate",
            "At Selection",
            ["Edit", "Separate"],
            Some("Cmd+E"),
            "{tracks?, at?|start/end, number_pieces?: bool, preserve_fades?: bool}",
            has_selection,
            separate
        ),
        cmd!("edit.separate_on_grid", "On Grid", ["Edit", "Separate"], None, "{tracks?, start?, end?}", has_range, separate_on_grid),
        cmd!("edit.separate_at_transients", "At Transients", ["Edit", "Separate"], None, "{sensitivity?: 0..1}", has_range, separate_at_transients),
        cmd!("edit.heal", "Heal Separation", ["Edit"], Some("Cmd+H"), "{tracks?, start?, end?}", has_selection, heal),
        cmd!("edit.trim_to_selection", "To Selection", ["Edit", "Trim"], Some("Cmd+T"), "{tracks?, start?, end?}", has_range, trim_to_selection),
        cmd!("edit.trim_start_to_insertion", "Start to Insertion", ["Edit", "Trim"], Some("Alt+Shift+7"), "{tracks?, at?}", has_selection, |e, p| {
            trim_edge(e, p, true)
        }),
        cmd!("edit.trim_end_to_insertion", "End to Insertion", ["Edit", "Trim"], Some("Alt+Shift+8"), "{tracks?, at?}", has_selection, |e, p| {
            trim_edge(e, p, false)
        }),
        cmd!("edit.trim_to_file_boundaries", "To File Boundaries", ["Edit", "Trim"], None, "{clips?}", has_selection, trim_to_file),
        cmd!(
            "edit.trim_start_to_fill_selection",
            "Start to Fill Selection",
            ["Edit", "Trim"],
            None,
            "{track?, tracks?, clip?, clips?, start?, end?}",
            has_range,
            |e, p| extend_edge_to_fill(e, p, true)
        ),
        cmd!(
            "edit.trim_end_to_fill_selection",
            "End to Fill Selection",
            ["Edit", "Trim"],
            None,
            "{track?, tracks?, clip?, clips?, start?, end?}",
            has_range,
            |e, p| extend_edge_to_fill(e, p, false)
        ),
        cmd!("edit.trim_to_fill_selection", "To Fill Selection", ["Edit", "Trim"], None, "{}", has_range, trim_to_fill),
        cmd!("edit.mute_clips", "Mute", ["Edit"], Some("Cmd+M"), "{clips?}", has_selection, mute_clips),
        cmd!(
            "edit.copy_to_new_playlist",
            "New Playlist",
            ["Edit", "Copy Selection to..."],
            Some("Alt+Shift+Down"),
            "{}",
            has_range,
            copy_to_new_playlist
        ),
        cmd!(
            "edit.strip_silence",
            "Strip Silence",
            ["Edit"],
            Some("Cmd+U"),
            "{threshold_db?: -48, min_length_ms?: 50, pad_before_ms?: 5, pad_after_ms?: 20, mode?: strip|extract|separate, name?, number?: 1, zeros?: 0, suffix?} (strip removes the silence; extract removes the audio and keeps the silence; separate separates the clips at the edges of the silence and does not remove any; with a name, the clips left in the selection are named name, zeros, a number counting up from number, suffix)",
            has_range,
            strip_silence
        ),
        cmd!(
            "edit.fades_create",
            "Create...",
            ["Edit", "Fades"],
            Some("Cmd+F"),
            "{shape?: linear|equal power|s-curve|exponential|logarithmic, tracks?, start?, end?, adjust_existing_shape?: false} or {clip: id, side: in|out, length: samples, shape?, curvature?: -1..1}",
            has_range,
            fades_create
        ),
        cmd!(
            "edit.offset_crossfade_in",
            "Offset Incoming Curve...",
            ["Edit", "Fades"],
            None,
            "{clip?, offset: samples inside the overlap}",
            super::fade_offset::available,
            |e, p| super::fade_offset::apply(e, p, true)
        ),
        cmd!(
            "edit.offset_crossfade_out",
            "Offset Outgoing Curve...",
            ["Edit", "Fades"],
            None,
            "{clip?, offset: samples inside the overlap}",
            super::fade_offset::available,
            |e, p| super::fade_offset::apply(e, p, false)
        ),
        cmd!("edit.link_crossfade_equal_gain", "Equal Gain", ["Edit", "Fades", "Link Curves"], None, "{}", super::fade_link::available, |e, _| {
            super::fade_link::apply(e, Some(soundcraft_model::fade_link::Law::EqualGain), "edit.link_crossfade_equal_gain")
        }),
        cmd!("edit.link_crossfade_equal_power", "Equal Power", ["Edit", "Fades", "Link Curves"], None, "{}", super::fade_link::available, |e, _| {
            super::fade_link::apply(e, Some(soundcraft_model::fade_link::Law::EqualPower), "edit.link_crossfade_equal_power")
        }),
        cmd!("edit.unlink_crossfade", "Unlink", ["Edit", "Fades", "Link Curves"], None, "{}", super::fade_link::available, |e, _| {
            super::fade_link::apply(e, None, "edit.unlink_crossfade")
        }),
        cmd!("edit.fades_delete", "Delete", ["Edit", "Fades"], None, "{tracks?, start?, end?}", has_selection, fades_delete),
        cmd!("edit.fade_to_start", "Fade to Start", ["Edit", "Fades"], Some("Cmd+Ctrl+D"), "{}", has_selection, |e, p| fade_to(e, p, true)),
        cmd!("edit.fade_to_end", "Fade to End", ["Edit", "Fades"], Some("Cmd+Ctrl+G"), "{}", has_selection, |e, p| fade_to(e, p, false)),
        cmd!(
            "edit.nudge",
            "Nudge",
            [],
            Some("Plus/Minus"),
            "{direction: 1|-1, count?: n, next?: bool (next larger value)} — nudges selected breakpoints in Clip Gain lanes or an exact crossfade range",
            has_selection,
            nudge
        ),
        cmd!(noundo "edit.nudge_selection_left", "Nudge Edit Range Left", ["Edit", "Selection"], Some("Alt+Shift+Left"), "{count?, next?}", has_selection, |e, p| nudge_selection(e, p, -1)),
        cmd!(noundo "edit.nudge_selection_right", "Nudge Edit Range Right", ["Edit", "Selection"], Some("Alt+Shift+Right"), "{count?, next?}", has_selection, |e, p| nudge_selection(e, p, 1)),
        cmd!(noundo "edit.nudge_start_earlier", "Start Earlier", ["Edit", "Selection", "Nudge Edit Endpoint"], None, "{count?, next?}", has_selection, |e, p| nudge_endpoint(e, p, true, -1)),
        cmd!(noundo "edit.nudge_start_later", "Start Later", ["Edit", "Selection", "Nudge Edit Endpoint"], None, "{count?, next?}", has_selection, |e, p| nudge_endpoint(e, p, true, 1)),
        cmd!(noundo "edit.nudge_end_earlier", "End Earlier", ["Edit", "Selection", "Nudge Edit Endpoint"], None, "{count?, next?}", has_selection, |e, p| nudge_endpoint(e, p, false, -1)),
        cmd!(noundo "edit.nudge_end_later", "End Later", ["Edit", "Selection", "Nudge Edit Endpoint"], None, "{count?, next?}", has_selection, |e, p| nudge_endpoint(e, p, false, 1)),
        cmd!(
            "edit.nudge_clip_start_earlier",
            "Start Earlier",
            ["Edit", "Nudge Clip Edge"],
            None,
            "{clip?, clips?, count?, next?}",
            has_nudgeable_audio,
            |e, p| nudge_clip_edge(e, p, true, -1)
        ),
        cmd!(
            "edit.nudge_clip_start_later",
            "Start Later",
            ["Edit", "Nudge Clip Edge"],
            None,
            "{clip?, clips?, count?, next?}",
            has_nudgeable_audio,
            |e, p| nudge_clip_edge(e, p, true, 1)
        ),
        cmd!(
            "edit.nudge_clip_end_earlier",
            "End Earlier",
            ["Edit", "Nudge Clip Edge"],
            None,
            "{clip?, clips?, count?, next?}",
            has_nudgeable_audio,
            |e, p| nudge_clip_edge(e, p, false, -1)
        ),
        cmd!(
            "edit.nudge_clip_end_later",
            "End Later",
            ["Edit", "Nudge Clip Edge"],
            None,
            "{clip?, clips?, count?, next?}",
            has_nudgeable_audio,
            |e, p| nudge_clip_edge(e, p, false, 1)
        ),
        cmd!("edit.nudge_content_left", "Nudge Clip Content Left", ["Edit"], None, "{clip?, clips?, count?, next?}", has_nudgeable_audio, |e, p| {
            nudge_content(e, p, -1)
        }),
        cmd!(
            "edit.nudge_content_right",
            "Nudge Clip Content Right",
            ["Edit"],
            None,
            "{clip?, clips?, count?, next?}",
            has_nudgeable_audio,
            |e, p| nudge_content(e, p, 1)
        ),
        cmd!(
            noundo "edit.mode",
            "Edit Mode",
            [],
            Some("F1-F4, Alt+1-4, `"),
            "{mode: shuffle|slip|spot|grid|relative_grid, snap_to_grid?: bool (Shuffle, Slip and Spot)}",
            always,
            set_mode
        ),
        cmd!(
            noundo "edit.snap_to_grid",
            "Snap to Grid",
            [],
            Some("Shift+F4"),
            "{value?: bool} (toggles when omitted) — in Shuffle, Slip and Spot the Edit cursor and selections snap to the grid",
            always,
            snap_to_grid
        ),
        cmd!(
            noundo "edit.shuffle_lock",
            "Shuffle Lock",
            [],
            None,
            "{value?: bool} (toggles when omitted) — keeps Shuffle mode from being chosen",
            always,
            shuffle_lock
        ),
        cmd!(noundo "edit.tool", "Edit Tool", [], Some("F5-F10, F6+F7, F7+F8, Cmd+6-7"), "{tool: zoom|trim|selector|grabber|scrubber|pencil|smart}", always, |e, p| {
            let t = str_param(p, "tool").and_then(soundcraft_model::Tool::from_id).ok_or_else(|| bad("edit.tool", "unknown tool"))?;
            e.session_mut().edit.tool = t;
            Ok(json!({"tool": t}))
        }),
        cmd!(
            "edit.tool_subtype",
            "Edit Tool Subtype",
            [],
            None,
            "{subtype: time|separate|object} — the Grabber subtype kept while the tool changes",
            always,
            |e, p| {
                let subtype =
                    str_param(p, "subtype").and_then(grabber_subtype_from_id).ok_or_else(|| bad("edit.tool_subtype", "unknown Grabber subtype"))?;
                e.session_mut().edit.values.insert(GRABBER_SUBTYPE_KEY.into(), f64::from(subtype));
                Ok(json!({"subtype": grabber_subtype_id(usize::from(subtype))}))
            }
        ),
        cmd!(
            "edit.move_clips",
            "Move Clips",
            [],
            None,
            "{clips?: [id], by?: samples, to?: position for the first clip that can move (Grid modes snap its sync point), track?: where the first clip's track goes; the others keep their distance}",
            has_selection,
            move_clips
        ),
        cmd!(
            "edit.trim_clip",
            "Trim Clip",
            [],
            None,
            "{clip: id, start?: position, end?: position} — moves the clip's edges like the Trim tool, in the current Edit mode",
            always,
            trim_clip
        ),
        cmd!("edit.consolidate", "Consolidate", ["Edit"], Some("Alt+Shift+3"), "{tracks?, start?, end?}", has_range, consolidate),
    ]
}

/// Saved Grabber subtype, in menu order. Stored as a session value so it reopens with the project.
pub const GRABBER_SUBTYPES: [&str; 3] = ["time", "separate", "object"];
pub const GRABBER_SUBTYPE_KEY: &str = "edit.grabber_subtype";

pub fn grabber_subtype(s: &Session) -> usize {
    usize::try_from(s.edit.value(GRABBER_SUBTYPE_KEY, 0.0) as i64).map_or(0, |value| value.min(GRABBER_SUBTYPES.len() - 1))
}

pub fn grabber_subtype_id(index: usize) -> &'static str {
    GRABBER_SUBTYPES.get(index).copied().unwrap_or(GRABBER_SUBTYPES[0])
}

pub fn grabber_subtype_from_id(id: &str) -> Option<u8> {
    GRABBER_SUBTYPES.iter().position(|name| *name == id).and_then(|index| u8::try_from(index).ok())
}

fn redo_steps(e: &mut Engine, p: &Value) -> Result<Value> {
    let steps = p.get("steps").map_or(Some(1), Value::as_u64).and_then(|steps| usize::try_from(steps).ok());
    let Some(steps) = steps.filter(|&steps| (1..=e.redo.len()).contains(&steps)) else {
        return Err(bad("edit.redo", "`steps` must be between one and the number of remaining redo steps"));
    };
    for _ in 0..steps {
        e.redo();
    }
    Ok(json!({"redone": true}))
}

fn shuffle(s: &Session) -> bool {
    s.edit.edit_mode == EditMode::Shuffle
}

fn set_mode(e: &mut Engine, p: &Value) -> Result<Value> {
    let m = str_param(p, "mode").and_then(EditMode::from_id).ok_or_else(|| bad("edit.mode", "mode must be shuffle|slip|spot|grid|relative_grid"))?;
    if m == EditMode::Shuffle && e.session().edit.flag(ops::SHUFFLE_LOCK) {
        return Err(bad("edit.mode", "Shuffle is locked"));
    }
    let snap = bool_or(p, "snap_to_grid", false) && !m.is_grid();
    let ed = &mut e.session_mut().edit;
    ed.edit_mode = m;
    ed.set_flag(ops::SNAP_TO_GRID, snap);
    if m.is_grid() {
        ed.set_flag(ops::RELATIVE_GRID, m == EditMode::GridRelative);
    }
    Ok(json!({"mode": m, "snap_to_grid": snap}))
}

fn snap_to_grid(e: &mut Engine, p: &Value) -> Result<Value> {
    if e.session().edit.edit_mode.is_grid() {
        return Err(bad("edit.snap_to_grid", "Grid mode always snaps"));
    }
    toggle_flag(e, p, ops::SNAP_TO_GRID)
}

fn shuffle_lock(e: &mut Engine, p: &Value) -> Result<Value> {
    if shuffle(e.session()) && bool_or(p, "value", true) {
        return Err(bad("edit.shuffle_lock", "leave Shuffle mode before locking it"));
    }
    toggle_flag(e, p, ops::SHUFFLE_LOCK)
}

fn has_last_selection(e: &Engine) -> std::result::Result<(), String> {
    if e.last_selection.is_some() { Ok(()) } else { Err("no previous selection to restore".into()) }
}

/// Remember the selection `before` had when a command changed it, for Restore Last Selection.
pub(crate) fn remember_selection(e: &mut Engine, before: &Session) {
    let (old, new) = (&before.edit, &e.session().edit);
    let tracks_changed = old.selected_tracks != new.selected_tracks;
    if old.selection == new.selection && !tracks_changed {
        return;
    }
    e.last_selection = Some((old.selection, old.selected_tracks.clone()));
    if tracks_changed {
        super::zoom_toggle::follow_selected_tracks(e);
    }
}

/// Swaps in the previous selection; `remember_selection` then keeps the one replaced, so
/// invoking it again goes back.
fn restore_selection(e: &mut Engine, _: &Value) -> Result<Value> {
    let (range, mut tracks) = e.last_selection.clone().ok_or_else(|| bad("edit.restore_last_selection", "no previous selection to restore"))?;
    tracks.retain(|t| e.session().track(*t).is_some());
    let ed = &mut e.session_mut().edit;
    ed.selection = range;
    ed.selected_tracks = tracks;
    Ok(json!({"selection": range}))
}

fn cut_copy(e: &mut Engine, p: &Value, cut: bool, id: &str) -> Result<Value> {
    let tracks = tracks_required(e, id, p)?;
    let range = range_param(e, id, p)?;
    let session = e.session_arc();
    let range = super::video_frames::snap_picture_range(e, &session, range, &tracks, None);
    if range.is_empty() {
        return Err(bad(id, "selection is empty"));
    }
    let mut cb = Clipboard::of_range(e.session(), range);
    let follow = e.session().edit.automation_follows_edit;
    for t in &tracks {
        // Cut carries only what it removes; a locked clip stays where it is (see `ops::take_range`).
        let s = e.session();
        let clips = if cut { ops::take_range(s, *t, range) } else { ops::copy_range(s, *t, range) };
        cb.push_clips(s, range.start, clips);
        let lanes = e
            .session()
            .track(*t)
            .map(|tr| {
                tr.automation
                    .iter()
                    .map(|l| {
                        let mut l2 = l.clone();
                        l2.points = l
                            .points
                            .iter()
                            .filter(|p| range.contains(p.at))
                            .map(|p| soundcraft_model::AutomationPoint { at: p.at - range.start, value: p.value })
                            .collect();
                        l2
                    })
                    .collect()
            })
            .unwrap_or_default();
        cb.automation.push(lanes);
    }
    cb.keep_auto_names(e.session());
    cb.markers = e
        .session()
        .markers
        .iter()
        .filter(|m| m.track.is_none() && m.kind == soundcraft_model::MarkerKind::Marker && range.contains(m.start))
        .map(|m| {
            let mut m = m.clone();
            m.end -= m.start;
            m.start -= range.start;
            m.end += m.start;
            m
        })
        .collect();
    if cut {
        let sh = shuffle(e.session());
        let s = e.session_mut();
        for t in &tracks {
            cut_track(s, *t, range, sh, follow);
        }
        s.edit.selection = soundcraft_time::Range::point(range.start);
        cb.cut_from = Some(range.start);
    }
    let n: usize = cb.tracks.iter().map(Vec::len).sum();
    e.clipboard = cb;
    Ok(json!({"clips": n, "length": range.len()}))
}

/// Remove `r` from a track, closing the gap in Shuffle mode; automation follows when `follow`.
fn cut_track(s: &mut Session, t: TrackId, r: soundcraft_time::Range, sh: bool, follow: bool) {
    if follow && let Some(tr) = s.track_mut(t) {
        for l in &mut tr.automation {
            l.clear_range(r.start, r.end);
        }
    }
    ops::clear_range(s, t, r, sh);
}

/// The clipboard for a paste, with the Auto Rename schemes of its clips put into the session first
/// ([`Clipboard::adopt_auto_names`]). A paste that succeeds stores it back in `e.clipboard`, so later
/// pastes find its schemes under their session keys; a refused paste leaves the clipboard as it was.
pub(super) fn clipboard_for_paste(e: &mut Engine) -> Clipboard {
    let mut cb = e.clipboard.clone();
    if cb.tracks.iter().flatten().any(|c| c.auto_name.is_some()) {
        cb.adopt_auto_names(e.session_mut());
    }
    cb
}

/// Pastes the clipboard at an explicit position or at the current edit insertion point.
fn paste(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.paste", p)?;
    let given = position_param(e, "edit.paste", p, "at")?;
    let mixed = super::video_frames::validate_mixed_paste(e.session(), &tracks, &e.clipboard)?;
    let cb = clipboard_for_paste(e);
    let session = e.session_arc();
    let s = &session;
    let requested_at = match given {
        Some(at) => at,
        None if s.edit.edit_mode == EditMode::GridRelative && s.edit.selection.is_empty() && cb.cut_from == Some(s.edit.selection.start) => {
            s.edit.selection.start
        }
        None if s.edit.edit_mode == EditMode::GridRelative => s.grid_line_at_or_before(s.edit.selection.start).saturating_add(cb.grid_offset),
        None => s.edit.selection.start,
    };
    let picture_only = tracks.iter().all(|id| s.track(*id).is_some_and(|track| track.kind == soundcraft_model::TrackKind::Video));
    let aligned = if mixed || picture_only { super::video_frames::snap_picture_paste(e, s, &tracks, &cb, requested_at) } else { None };
    let at = if mixed {
        let at = aligned.ok_or_else(|| bad("edit.paste", "the picture frame timing is unavailable"))?;
        let length = cb.tracks.iter().flatten().map(Clip::end).max().unwrap_or(0).max(cb.length);
        if at < 0 || at.saturating_add(length) > soundcraft_time::MAX_POSITION {
            return Err(bad("edit.paste", "aligning this edit to a picture frame would put it outside the timeline"));
        }
        at
    } else {
        aligned.map_or(requested_at, |at| at.max(0))
    };
    let sh = shuffle(s) && !cb.automation_only;
    let follow = s.edit.automation_follows_edit;
    let replace = Some(s.edit.selection).filter(|r| sh && given.is_none() && !r.is_empty());
    let s = e.session_mut();
    let mut pasted = 0;
    for (i, t) in tracks.iter().enumerate() {
        let Some(clips) = cb.tracks.get(i % cb.tracks.len().max(1)) else { continue };
        if let Some(r) = replace {
            cut_track(s, *t, r, true, follow);
        }
        pasted += ops::paste(s, *t, at, clips, cb.length, sh).map_err(|why| bad("edit.paste", why))?.len();
        if follow && let (Some(lanes), Some(tr)) = (cb.automation.get(i % cb.automation.len().max(1)), s.track_mut(*t)) {
            for l in lanes {
                let dst = tr.lane_mut(&l.param);
                if !l.points.is_empty() {
                    dst.clear_range(at, at + cb.length);
                }
                for pt in &l.points {
                    dst.set_point(pt.at + at, pt.value);
                }
            }
        }
    }
    s.edit.selection = soundcraft_time::Range::new(at, at + cb.length);
    e.clipboard = cb;
    if mixed {
        let shift = at.saturating_sub(requested_at);
        Ok(
            json!({"pasted": pasted, "frame_alignment": {"requested_at": requested_at, "at": at, "shift_samples": shift, "audio_shift_samples": shift}}),
        )
    } else {
        Ok(json!({"pasted": pasted}))
    }
}

fn clear(e: &mut Engine, p: &Value) -> Result<Value> {
    let mut tracks = tracks_required(e, "edit.clear", p)?;
    let range = range_param(e, "edit.clear", p)?;
    let ids = clip_ids_param(e, p);
    if !range.is_empty() {
        let s = e.session();
        let mut seen: std::collections::HashSet<_> = tracks.iter().copied().collect();
        let members: Vec<_> =
            tracks.iter().flat_map(|folder| ops::folder_overview_tracks(s, *folder)).map(|track| track.id).filter(|id| seen.insert(*id)).collect();
        tracks.extend(members);
    }
    let sh = shuffle(e.session());
    let s = e.session_mut();
    let mut n = 0;
    if range.is_empty() && !ids.is_empty() {
        n = ops::remove_clips(s, &ids, sh);
        s.edit.selected_clips.clear();
    } else {
        for t in &tracks {
            n += ops::clear_range(s, *t, range, sh).len();
        }
    }
    Ok(json!({"removed": n}))
}

fn has_layer_clear_range(e: &Engine) -> std::result::Result<(), String> {
    let edit = &e.session().edit;
    if edit.selection.is_empty() || edit.selected_tracks.is_empty() { Err("make an edit range first".into()) } else { Ok(()) }
}

fn clear_front_layer(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "edit.clear_front_layer";
    let range = range_param(e, cmd, p)?;
    if range.is_empty() {
        return Err(bad(cmd, "make an edit range first"));
    }
    let plans = tracks_required(e, cmd, p)?
        .into_iter()
        .filter_map(|id| e.session().track(id))
        .filter_map(|track| {
            let ranges = ops::front_layer_ranges(track.clips(), range);
            ranges.iter().any(|ranges| !ranges.is_empty()).then_some((track.id, ranges))
        })
        .collect::<Vec<_>>();
    if plans.is_empty() {
        return Ok(json!({"removed": 0}));
    }
    let s = e.session_mut();
    let removed: usize = plans.into_iter().map(|(track, ranges)| ops::clear_front_layer(s, track, ranges)).sum();
    let selected = s.edit.selected_clips.iter().copied().filter(|id| s.find_clip(*id).is_some()).collect();
    s.edit.selected_clips = selected;
    Ok(json!({"removed": removed}))
}

fn delete_clip_keep_selection(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "edit.delete_clip_keep_selection";
    let id = clip_id(p, cmd)?;
    let s = e.session_mut();
    // Removing the clip in place also keeps a later selected clip at its original time in Shuffle mode.
    let removed = ops::remove_clips(s, &[id], false);
    if removed == 0 {
        return Err(bad(cmd, "clip not found on an active playlist"));
    }
    s.edit.selected_clips.retain(|selected| *selected != id);
    Ok(json!({"removed": removed}))
}

fn reset_clip_gain(e: &mut Engine, p: &Value, command: &str) -> Result<Value> {
    let range = range_param(e, command, p)?;
    let explicit_range = ["start", "end", "length"].iter().any(|key| p.get(key).is_some_and(|value| !value.is_null()));
    if range.is_empty() && explicit_range {
        return Ok(json!({"clips": 0}));
    }
    let explicit_clips = p.get("clip").is_some() || p.get("clips").is_some();
    let explicit_tracks = p.get("track").is_some() || p.get("tracks").is_some();
    let session = e.session();
    let ids = if explicit_clips || range.is_empty() || (!explicit_tracks && !explicit_range && !session.edit.selected_clips.is_empty()) {
        clip_ids_param(e, p)
    } else {
        tracks_param(e, command, p)?
            .into_iter()
            .filter_map(|id| session.track(id))
            .flat_map(|track| track.clips().iter().filter(|clip| clip.range().overlaps(&range)))
            .map(|clip| clip.id)
            .collect()
    };
    let mut changed = 0;
    for id in ids {
        let Some((_, clip)) = e.session().find_clip(id).filter(|(_, clip)| clip.is_audio()) else { continue };
        let hit = if range.is_empty() { Some(clip.range()) } else { clip.range().intersect(&range) };
        let Some(hit) = hit else { continue };
        let (start, end) = (hit.start - clip.start, hit.end - clip.start);
        let Some((gain, points)) = clear_clip_gain_span(clip, start, end) else { continue };
        let session = e.session_mut();
        let Some(clip) = session.find_clip_mut(id) else { continue };
        clip.gain_db = gain;
        clip.gain_env = points;
        changed += 1;
    }
    Ok(json!({"clips": changed}))
}

fn clear_clip_gain_span(clip: &Clip, start: Samples, end: Samples) -> Option<(f32, Vec<(Samples, f32)>)> {
    if start == 0 && end == clip.length {
        return (clip.gain_db != 0.0 || !clip.gain_env.is_empty()).then(|| (0.0, Vec::new()));
    }
    let unity = -clip.gain_db;
    if clip.env_db_at(start) == unity
        && clip.env_db_at(end - 1) == unity
        && clip.gain_env.iter().all(|&(at, gain)| !(start..end).contains(&at) || gain == unity)
    {
        return None;
    }
    // The range is half-open. Adjacent sample anchors protect both outside portions
    // without pulling the gain toward unity across either edit boundary.
    let mut points = Vec::with_capacity(clip.gain_env.len() + 4);
    points.extend(clip.gain_env.iter().copied().take_while(|&(at, _)| at < start));
    if start > 0 && points.last().is_none_or(|&(at, _)| at != start - 1) {
        points.push((start - 1, clip.env_db_at(start - 1)));
    }
    points.push((start, unity));
    if end - start > 1 {
        points.push((end - 1, unity));
    }
    if end < clip.length && !clip.gain_env.iter().any(|&(at, _)| at == end) {
        points.push((end, clip.env_db_at(end)));
    }
    points.extend(clip.gain_env.iter().copied().filter(|&(at, _)| at >= end));
    Some((clip.gain_db, points))
}

#[cfg(test)]
mod closed_folder_tests {
    use super::*;
    use soundcraft_model::{FileFormat, TrackKind};

    #[test]
    fn registered_selection_movement_skips_hidden_and_collapsed_tracks() {
        let mut e = Engine::default();
        let add = |e: &mut Engine, name: &str, kind: &str| {
            e.execute("track.new", &json!({"name": name, "kind": kind})).unwrap()["tracks"][0].as_u64().unwrap()
        };
        let before = add(&mut e, "Before", "audio");
        let hidden = add(&mut e, "Hidden", "audio");
        let folder = add(&mut e, "Group", "folder");
        let child = add(&mut e, "Child", "audio");
        let after = add(&mut e, "After", "audio");
        e.session_mut().track_mut(TrackId(hidden)).unwrap().hidden = true;
        e.session_mut().track_mut(TrackId(folder)).unwrap().folder_open = false;
        e.session_mut().track_mut(TrackId(child)).unwrap().folder = Some(TrackId(folder));
        e.execute("edit.select", &json!({"tracks": [before], "start": 1000, "end": 2600})).unwrap();
        let undo = e.undo_history().len();
        let selection = e.session().edit.selection;
        for (command, expected) in [
            ("edit.move_selection_down", folder),
            ("edit.move_selection_down", after),
            ("edit.move_selection_down", after),
            ("edit.move_selection_up", folder),
            ("edit.move_selection_up", before),
        ] {
            e.execute(command, &json!({})).unwrap();
            assert_eq!(e.session().edit.selected_tracks, [TrackId(expected)]);
            assert_eq!(e.session().edit.selection, selection);
            assert_eq!(e.undo_history().len(), undo);
        }
    }

    #[test]
    fn clear_from_closed_folder_edits_visible_members_and_undoes_together() {
        let mut e = Engine::default();
        e.execute(
            "track.new",
            &json!({"rows": [
                {"kind": "folder", "name": "Band"}, {"kind": "folder", "name": "Vocals"},
                {"name": "Lead"}, {"name": "Harmony"}, {"name": "Hidden take"}, {"name": "Outside"}
            ]}),
        )
        .unwrap();
        for (tracks, folder) in [(vec!["Lead", "Vocals", "Hidden take"], "Band"), (vec!["Harmony"], "Vocals")] {
            e.execute("track.move_to_folder", &json!({"tracks": tracks, "folder": folder})).unwrap();
        }
        e.execute("track.hide", &json!({"track": "Hidden take", "hidden": true})).unwrap();
        e.execute("track.folder_toggle", &json!({"track": "Band", "open": false})).unwrap();
        let s = e.session_mut();
        s.edit.edit_mode = EditMode::Slip;
        let wave = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.1; 1000]] };
        let source = crate::io::add_source(s, "Signal.wav", wave, None, FileFormat::Wav);
        let ids: Vec<_> = s.tracks.iter().filter(|track| track.kind == TrackKind::Audio).map(|track| track.id).collect();
        for id in ids {
            let clip = Clip::audio(s.new_clip_id(), "Signal", source, 0, 0, 1000);
            s.track_mut(id).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        e.execute("edit.select", &json!({"tracks": ["Band"], "start": 250, "end": 750})).unwrap();
        let before = e.session_arc();
        let undo = e.undo_history().len();
        assert_eq!(e.run("edit.clear").unwrap()["removed"], 2);
        for name in ["Lead", "Harmony"] {
            let clips = e.session().track_by_name(name).unwrap().clips();
            assert_eq!(clips.iter().map(|clip| (clip.start, clip.end())).collect::<Vec<_>>(), [(0, 250), (750, 1000)]);
        }
        for name in ["Outside", "Hidden take"] {
            assert_eq!(e.session().track_by_name(name), before.track_by_name(name));
        }
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session().tracks, before.tracks);
    }
}

fn clear_automation(e: &mut Engine, p: &Value, which: Option<&str>) -> Result<Value> {
    let tracks = tracks_required(e, "edit.clear_automation", p)?;
    let r = range_param(e, "edit.clear_automation", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            for l in &mut tr.automation {
                let hit = match which {
                    None => true,
                    Some("pan") => matches!(l.param, soundcraft_model::AutoParam::Pan(_)),
                    Some(_) => matches!(l.param, soundcraft_model::AutoParam::Plugin { .. }),
                };
                if hit {
                    n += l.clear_range(r.start, r.end);
                }
            }
        }
    }
    Ok(json!({"points_removed": n}))
}

const MAX_FILL_REPEATS: Samples = 10_000;
const MAX_FILL_AUTOMATION_POINTS: usize = 1_000_000;

fn repeat_to_fill(e: &mut Engine, p: &Value) -> Result<Value> {
    let range = range_param(e, "edit.paste_repeat_to_fill", p)?;
    let len = e.clipboard.length.max(1);
    let tracks = tracks_required(e, "edit.paste_repeat_to_fill", p)?;
    if e.clipboard.automation_only {
        return repeat_automation_to_fill(e, &tracks, range);
    }
    let cb = clipboard_for_paste(e);
    let s = e.session_mut();
    let mut at = range.start;
    let mut n = 0;
    while at < range.end && n < MAX_FILL_REPEATS {
        for (i, t) in tracks.iter().enumerate() {
            if let Some(clips) = cb.tracks.get(i % cb.tracks.len().max(1)) {
                let trimmed: Vec<_> = clips
                    .iter()
                    .filter(|c| at + c.start < range.end)
                    .map(|c| {
                        let mut c = c.clone();
                        if at + c.end() > range.end {
                            c.trim_end_to(range.end - at);
                        }
                        c
                    })
                    .collect();
                let _ = ops::paste(s, *t, at, &trimmed, (range.end - at).min(len), false);
            }
        }
        at += len;
        n += 1;
    }
    e.clipboard = cb;
    Ok(json!({"repeats": n}))
}

fn repeat_automation_to_fill(e: &mut Engine, tracks: &[TrackId], range: soundcraft_time::Range) -> Result<Value> {
    let id = "edit.paste_repeat_to_fill";
    let range = soundcraft_time::Range::new(range.start.max(0), range.end.max(0));
    let length = e.clipboard.length;
    if range.is_empty() || length <= 0 {
        return Err(bad(id, "automation fill needs a nonempty source and destination range"));
    }
    let repeats = (range.len() - 1) / length + 1;
    if repeats > MAX_FILL_REPEATS {
        return Err(bad(id, "automation fill would exceed 10,000 repeats"));
    }
    let automation = &e.clipboard.automation;
    let lanes_for = |i: usize| automation.get(i % automation.len().max(1)).into_iter().flatten().filter(|lane| !lane.points.is_empty());
    let total = tracks
        .iter()
        .enumerate()
        .flat_map(|(i, _)| lanes_for(i))
        .fold(0usize, |total, lane| total.saturating_add(lane.points.len().saturating_add(2).saturating_mul(repeats as usize).saturating_add(2)));
    if total == 0 {
        return Err(bad(id, "no automation has been copied"));
    }
    if total > MAX_FILL_AUTOMATION_POINTS {
        return Err(bad(id, "automation fill would generate too many points"));
    }

    let automation = automation.clone();
    let s = e.session_mut();
    for (i, id) in tracks.iter().enumerate() {
        let Some(sources) = automation.get(i % automation.len().max(1)) else { continue };
        let Some(track) = s.track_mut(*id) else { continue };
        let mut seen = std::collections::HashSet::new();
        for source in sources.iter().filter(|&lane| !lane.points.is_empty() && seen.insert(&lane.param)) {
            let base = super::mix::current_value(track, &source.param);
            let dst = track.lane_mut(&source.param);
            let mut points = Vec::new();
            let first = range.start.saturating_sub(1).max(0);
            if first < range.start {
                points.push(AutomationPoint { at: first, value: dst.value_at(first, base) });
            }
            for i in 0..repeats {
                let at = range.start + i * length;
                let last = length.min(range.end - at) - 1;
                points.push(AutomationPoint { at, value: source.value_at(0, base) });
                points.extend(
                    source.points.iter().filter(|pt| pt.at > 0 && pt.at < last).map(|pt| AutomationPoint { at: at + pt.at, value: pt.value }),
                );
                if last > 0 {
                    points.push(AutomationPoint { at: at + last, value: source.value_at(last, base) });
                }
            }
            points.push(AutomationPoint { at: range.end, value: dst.value_at(range.end, base) });
            let start = dst.points.partition_point(|point| point.at < first);
            let end = dst.points.partition_point(|point| point.at <= range.end);
            dst.points.splice(start..end, points);
        }
    }
    Ok(json!({"repeats": repeats}))
}

fn select_all(e: &mut Engine, _: &Value) -> Result<Value> {
    let s = e.session_mut();
    s.edit.selected_tracks = s.tracks.iter().filter(|t| !t.hidden).map(|t| t.id).collect();
    let end = s.content_end();
    s.edit.selection = soundcraft_time::Range::new(0, end);
    Ok(json!({"tracks": s.edit.selected_tracks.len(), "end": end}))
}

fn select_visible_material(e: &mut Engine, _: &Value) -> Result<Value> {
    let s = e.session();
    let mut tracks = Vec::new();
    let mut end = 0;
    for track in s.tracks.iter().filter(|t| s.track_shown(t)) {
        tracks.push(track.id.0);
        if let Some(playlist) = track.playlist() {
            end = end.max(playlist.end());
        }
    }
    select(e, &json!({"tracks": tracks, "start": 0, "end": end, "exact": true}))
}

/// Adds eligible members of every selected active Edit group and returns tracks in timeline order.
pub(super) fn add_group_members(s: &Session, t: &mut Vec<TrackId>, automation: bool) {
    let groups_enabled = !s.edit.flag(soundcraft_model::GROUPS_SUSPENDED);
    let extra: Vec<TrackId> = s
        .groups
        .iter()
        .filter(|g| groups_enabled && g.active && g.edit && g.members.iter().any(|m| t.contains(m)))
        .flat_map(|g| g.members.iter().copied())
        .filter(|id| !automation || s.track(*id).and_then(soundcraft_model::shown_automation).is_some())
        .collect();
    for m in extra {
        if !t.contains(&m) {
            t.push(m);
        }
    }
    let order: Vec<TrackId> = s.tracks.iter().map(|x| x.id).collect();
    t.sort_by_key(|x| order.iter().position(|o| o == x).unwrap_or(usize::MAX));
}

/// Selecting clips also selects their range and tracks (Grabber click).
fn select_clip_ids(s: &Session, ed: &mut soundcraft_model::EditState, c: Vec<ClipId>) -> bool {
    let mut range: Option<soundcraft_time::Range> = None;
    let mut trs = Vec::new();
    for id in &c {
        if let Some((tid, clip)) = s.find_clip(*id) {
            range = Some(range.map_or(clip.range(), |r| soundcraft_time::Range::new(r.start.min(clip.start), r.end.max(clip.end()))));
            if !trs.contains(&tid) {
                trs.push(tid);
            }
        }
    }
    if let Some(r) = range {
        ed.selection = r;
        ed.selected_tracks = trs;
    }
    ed.selected_clips = c;
    range.is_some()
}

pub(super) fn select(e: &mut Engine, p: &Value) -> Result<Value> {
    select_with_picture_snap(e, p, true)
}

fn select_with_picture_snap(e: &mut Engine, p: &Value, picture_snap: bool) -> Result<Value> {
    let tracks = if p.get("tracks").is_some() || p.get("track").is_some() { Some(tracks_param(e, "edit.select", p)?) } else { None };
    let st = position_param(e, "edit.select", p, "start")?;
    let en = position_param(e, "edit.select", p, "end")?;
    let clips =
        p.get("clips").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(soundcraft_model::ClipId).collect::<Vec<_>>());
    let sources =
        p.get("sources").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(soundcraft_model::SourceId).collect::<Vec<_>>());
    let list_changes = clips.is_some() || sources.is_some() || st.is_some();
    let exact = bool_or(p, "exact", false);
    let origin = track_param(e, "edit.select", p, "origin_track")?;
    let session = e.session_arc();
    let s = &session;
    let mut ed = s.edit.clone();
    if let Some(mut t) = tracks {
        if !exact {
            let origin = origin.or_else(|| match t.as_slice() {
                [track] if st.is_some() && clips.is_none() => Some(*track),
                _ => None,
            });
            let automation = origin.and_then(|id| s.track(id)).and_then(soundcraft_model::shown_automation).is_some();
            add_group_members(s, &mut t, automation);
        }
        ed.selected_tracks = t;
    }
    match (st, en) {
        (Some(a), Some(b)) => ed.selection = soundcraft_time::Range::new(a.max(0), b.max(0)),
        (Some(a), None) => ed.selection = soundcraft_time::Range::point(a.max(0)),
        _ => {}
    }
    if picture_snap && st.is_some() && en.is_some() && clips.is_none() {
        ed.selection = super::video_frames::snap_picture_range(e, s, ed.selection, &ed.selected_tracks, origin);
    }
    if let Some(c) = clips {
        select_clip_ids(s, &mut ed, c);
    } else if list_changes {
        ed.selected_clips.clear();
    }
    if list_changes {
        let mut known: std::collections::BTreeSet<_> = s.sources.iter().map(|f| f.id).collect();
        ed.selected_sources = sources.unwrap_or_default().into_iter().filter(|id| known.remove(id)).collect();
    }
    if ed.link_timeline_edit {
        ed.timeline_selection = ed.selection;
    }
    let out = json!({"selection": ed.selection, "tracks": ed.selected_tracks, "clips": ed.selected_clips, "sources": ed.selected_sources});
    if ed != s.edit {
        e.session_mut().edit = ed;
    }
    Ok(out)
}

fn range_to_clips(e: &mut Engine, include_partial: bool) -> Result<Value> {
    let s = e.session();
    let range = s.edit.selection;
    let clips: Vec<_> = s
        .tracks
        .iter()
        .filter(|t| s.edit.selected_tracks.contains(&t.id))
        .flat_map(|t| t.clips())
        .filter(|c| {
            !range.is_empty()
                && !c.range().is_empty()
                && if include_partial { c.range().overlaps(&range) } else { range.start <= c.start && c.end() <= range.end }
        })
        .map(|c| c.id)
        .collect();
    if clips.is_empty() {
        return Ok(json!({"selection": range, "tracks": s.edit.selected_tracks, "clips": s.edit.selected_clips, "sources": s.edit.selected_sources}));
    }
    select(e, &json!({"clips": clips}))
}

fn has_selected_clips(e: &Engine) -> std::result::Result<(), String> {
    if e.session().edit.selected_clips.is_empty() { Err("select clip objects first".into()) } else { Ok(()) }
}

fn clips_to_range(e: &mut Engine, _: &Value) -> Result<Value> {
    let s = e.session();
    let mut edit = s.edit.clone();
    let clips = std::mem::take(&mut edit.selected_clips);
    if select_clip_ids(s, &mut edit, clips) {
        edit.selected_clips.clear();
        if edit.link_timeline_edit {
            edit.timeline_selection = edit.selection;
        }
        let range = edit.selection;
        e.session_mut().edit = edit;
        Ok(json!({"selection": range}))
    } else {
        Ok(json!({"selection": s.edit.selection}))
    }
}

fn shift_selection(e: &mut Engine, dir: i64) -> Result<Value> {
    let s = e.session_mut();
    let len = s.edit.selection.len().max(1);
    s.edit.selection = s.edit.selection.shifted(dir * len);
    if s.edit.selection.start < 0 {
        s.edit.selection = s.edit.selection.shifted(-s.edit.selection.start);
    }
    Ok(json!({"selection": s.edit.selection}))
}

fn unlinked_ranges(e: &Engine) -> std::result::Result<(), String> {
    if e.session().edit.link_timeline_edit { Err("unlink timeline and edit selection first".into()) } else { Ok(()) }
}

fn copy_endpoint(e: &mut Engine, to_timeline: bool, start: bool) -> Result<Value> {
    let edit = &e.session().edit;
    let (source, target) = if to_timeline { (edit.selection, edit.timeline_selection) } else { (edit.timeline_selection, edit.selection) };
    let (a, b) = if start { (source.start, target.end) } else { (target.start, source.end) };
    if a > b {
        return Ok(json!({"selection": target, "copied": false}));
    }
    let selection = soundcraft_time::Range::new(a, b);
    if selection != target {
        let edit = &mut e.session_mut().edit;
        if to_timeline {
            edit.timeline_selection = selection;
        } else {
            edit.selection = selection;
        }
    }
    Ok(json!({"selection": selection, "copied": true}))
}

fn playing(e: &Engine) -> std::result::Result<(), String> {
    if e.transport.playing { Ok(()) } else { Err("start playback first".into()) }
}

fn capture_selection_edge(e: &mut Engine, start: bool) -> Result<Value> {
    let current = e.session().edit.selection;
    let at = e.transport.position.clamp(0, soundcraft_time::MAX_POSITION);
    let range = if start { soundcraft_time::Range::new(at, current.end.max(at)) } else { soundcraft_time::Range::new(current.start.min(at), at) };
    if range != current {
        super::tab::set_selection(e.session_mut(), range);
    }
    Ok(json!({"selection": range}))
}

fn scale_selection(e: &mut Engine, f: f64) -> Result<Value> {
    let s = e.session_mut();
    let len = soundcraft_time::to_samples(s.edit.selection.len() as f64 * f);
    s.edit.selection.end = s.edit.selection.start.saturating_add(len);
    Ok(json!({"selection": s.edit.selection}))
}

/// Adds the nearest track above (`dir` < 0) or below the selected ones that the Edit window shows.
fn move_selection_track(e: &mut Engine, direction: i64) -> Result<Value> {
    let session = e.session();
    let mut shown: Vec<_> = session.tracks.iter().filter(|track| session.track_shown(track)).map(|track| track.id).collect();
    if direction < 0 {
        shown.reverse();
    }
    let current = session.edit.selected_tracks.first();
    let next = shown.windows(2).find(|pair| pair.first() == current).map(|pair| pair[1]);
    let Some(next) = next else { return Ok(json!({"moved": false})) };
    let range = session.edit.selection;
    select(e, &json!({"tracks": [next], "start": range.start, "end": range.end, "exact": true}))
}

fn extend_tracks(e: &mut Engine, dir: i64) -> Result<Value> {
    let s = e.session();
    let shown = |t: &&soundcraft_model::Track| !t.hidden && t.folder.and_then(|f| s.track(f)).is_none_or(|f| f.folder_open);
    let idxs: Vec<usize> = s.edit.selected_tracks.iter().filter_map(|t| s.track_index(*t)).collect();
    let next = match (idxs.iter().min(), idxs.iter().max()) {
        (Some(&top), _) if dir < 0 => s.tracks.iter().take(top).rev().find(shown),
        (_, Some(&bottom)) if dir > 0 => s.tracks.iter().skip(bottom + 1).find(shown),
        (None, _) => s.tracks.iter().find(shown),
        _ => None,
    }
    .map(|t| t.id);
    let s = e.session_mut();
    if let Some(t) = next {
        if dir < 0 {
            s.edit.selected_tracks.insert(0, t);
        } else {
            s.edit.selected_tracks.push(t);
        }
    }
    Ok(json!({"tracks": s.edit.selected_tracks}))
}

fn duplicate(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.duplicate", p)?;
    let range = range_param(e, "edit.duplicate", p)?;
    if range.is_empty() {
        return Err(bad("edit.duplicate", "selection is empty"));
    }
    let sh = shuffle(e.session());
    let follow = e.session().edit.automation_follows_edit;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let clips = ops::copy_range(s, *t, range);
        n += ops::paste(s, *t, range.end, &clips, range.len(), sh).map_err(|why| bad("edit.duplicate", why))?.len();
        if follow && let Some(tr) = s.track_mut(*t) {
            for l in &mut tr.automation {
                let pts: Vec<_> = l.points.iter().filter(|p| range.contains(p.at)).copied().collect();
                for pt in pts {
                    l.set_point(pt.at + range.len(), pt.value);
                }
            }
        }
    }
    s.edit.selection = range.shifted(range.len());
    Ok(json!({"clips": n}))
}

fn repeat(e: &mut Engine, p: &Value) -> Result<Value> {
    let count = i64_or(p, "count", 1).clamp(1, 999);
    let tracks = tracks_required(e, "edit.repeat", p)?;
    let range = range_param(e, "edit.repeat", p)?;
    if range.is_empty() {
        return Err(bad("edit.repeat", "selection is empty"));
    }
    let sh = shuffle(e.session());
    let s = e.session_mut();
    for t in &tracks {
        let clips = ops::copy_range(s, *t, range);
        for k in 1..=count {
            let at = range.start.saturating_add(range.len().saturating_mul(k));
            ops::paste(s, *t, at, &clips, range.len(), sh).map_err(|why| bad("edit.repeat", why))?;
        }
    }
    Ok(json!({"repeats": count}))
}

fn shift(e: &mut Engine, p: &Value) -> Result<Value> {
    let by = position_param(e, "edit.shift", p, "by")?.ok_or_else(|| bad("edit.shift", "`by` is required"))?;
    let later = bool_or(p, "later", true);
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let n = ops::move_clips(s, &ids, if later { by } else { -by }, &[]);
    Ok(json!({"moved": n}))
}

fn insert_silence(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.insert_silence", p)?;
    let range = range_param(e, "edit.insert_silence", p)?;
    let sh = shuffle(e.session());
    let follow = e.session().edit.automation_follows_edit;
    let s = e.session_mut();
    for t in &tracks {
        if sh {
            ops::make_room(s, *t, range.start, range.len()).map_err(|why| bad("edit.insert_silence", why))?;
        } else {
            ops::clear_range(s, *t, range, false);
            if follow && let Some(tr) = s.track_mut(*t) {
                for l in &mut tr.automation {
                    l.clear_range(range.start, range.end);
                }
            }
        }
    }
    Ok(json!({"inserted": range.len()}))
}

fn separate(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "edit.separate";
    let number_pieces = match p.get("number_pieces") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(cmd, "`number_pieces` must be boolean"))?,
    };
    let preserve_fades = match p.get("preserve_fades") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(cmd, "`preserve_fades` must be boolean"))?,
    };
    let tracks = tracks_required(e, cmd, p)?;
    let points: Vec<i64> = if let Some(at) = position_param(e, cmd, p, "at")? {
        vec![at]
    } else {
        let r = range_param(e, cmd, p)?;
        if r.is_empty() { vec![r.start] } else { vec![r.start, r.end] }
    };
    let n = ops::separate_at_edit_with_fades(e.session_mut(), &tracks, &points, number_pieces, preserve_fades);
    Ok(json!({"separated": n}))
}

/// Separates selected clips at every active Grid boundary in the requested range.
fn separate_on_grid(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.separate_on_grid", p)?;
    let r = range_param(e, "edit.separate_on_grid", p)?;
    let s = e.session_mut();
    let max = if s.edit.grid_clips_markers { usize::MAX } else { 10_001 };
    let lines = s.grid_lines(r.start, r.end, max);
    if lines.len() > 10_000 {
        return Err(bad("edit.separate_on_grid", "the range contains more than 10,000 grid boundaries"));
    }
    let mut n = 0;
    for t in &tracks {
        for at in &lines {
            n += ops::separate_at(s, *t, *at);
        }
    }
    Ok(json!({"separated": n}))
}

fn separate_at_transients(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.separate_at_transients", p)?;
    let r = range_param(e, "edit.separate_at_transients", p)?;
    let sens = f32_or(p, "sensitivity", 0.5).clamp(0.0, 1.0);
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let hits = crate::io::transients_in(s, *t, r, sens);
        for at in hits {
            n += ops::separate_at(s, *t, at);
        }
    }
    Ok(json!({"separated": n}))
}

fn heal(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.heal", p)?;
    let mut r = range_param(e, "edit.heal", p)?;
    if r.is_empty() {
        r = soundcraft_time::Range::new(r.start - 1, r.start + 1);
    }
    let s = e.session_mut();
    let n: usize = tracks.iter().map(|t| ops::heal(s, *t, r)).sum();
    Ok(json!({"healed": n}))
}

fn trim_to_selection(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.trim_to_selection", p)?;
    let r = range_param(e, "edit.trim_to_selection", p)?;
    let s = e.session_mut();
    let n: usize = tracks.iter().map(|t| ops::trim_to(s, *t, r)).sum();
    Ok(json!({"trimmed": n}))
}

fn trim_edge(e: &mut Engine, p: &Value, start: bool) -> Result<Value> {
    let tracks = tracks_required(e, "edit.trim", p)?;
    let at = position_param(e, "edit.trim", p, "at")?.unwrap_or(e.session().edit.selection.start);
    let s = e.session_mut();
    let n: usize = tracks.iter().map(|t| if start { ops::trim_start_to(s, *t, at) } else { ops::trim_end_to(s, *t, at) }).sum();
    Ok(json!({"trimmed": n}))
}

fn trim_to_file(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let mut n = 0;
    for id in ids {
        if let Some((frames, lo, hi)) = trim_limits(s, id)
            && let Some(c) = s.find_clip_mut(id)
        {
            let (file_start, file_end) = file_span(c, frames);
            c.trim_start_to(file_start.max(lo));
            c.trim_end_to(file_end.min(hi));
            n += 1;
        }
    }
    Ok(json!({"trimmed": n}))
}

fn trim_to_fill(e: &mut Engine, p: &Value) -> Result<Value> {
    let r = range_param(e, "edit.trim_to_fill_selection", p)?;
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let mut n = 0;
    for id in ids {
        if let Some((frames, lo, hi)) = trim_limits(s, id)
            && let Some(c) = s.find_clip_mut(id)
        {
            let (file_start, file_end) = file_span(c, frames);
            c.trim_start_to(r.start.max(file_start).max(lo));
            c.trim_end_to(r.end.min(file_end).min(hi));
            n += 1;
        }
    }
    Ok(json!({"trimmed": n}))
}

/// Extend the chosen edge toward its selection boundary without shortening the clip.
fn extend_edge_to_fill(e: &mut Engine, p: &Value, start: bool) -> Result<Value> {
    let cmd = if start { "edit.trim_start_to_fill_selection" } else { "edit.trim_end_to_fill_selection" };
    let r = range_param(e, cmd, p)?;
    let s = e.session();
    let explicit_clips = p.get("clip").is_some() || p.get("clips").is_some();
    let explicit_tracks = p.get("track").is_some() || p.get("tracks").is_some();
    let ids = if explicit_clips || (!explicit_tracks && !s.edit.selected_clips.is_empty()) {
        clip_ids_param(e, p)
    } else {
        // A selection drawn entirely in a gap touches neither clip. Look outward from the
        // far side of the selection and use the bordering clip, even if the gap is larger.
        tracks_required(e, cmd, p)?
            .into_iter()
            .filter_map(|id| s.track(id))
            .filter_map(|t| {
                if start {
                    t.clips().iter().filter(|c| c.end() >= r.end).min_by_key(|c| c.start)
                } else {
                    t.clips().iter().filter(|c| c.start <= r.start).max_by_key(|c| c.end())
                }
            })
            .map(|c| c.id)
            .collect()
    };
    let mut trimmed = 0;
    for id in ids {
        let s = e.session();
        let Some((frames, lo, hi)) = trim_limits(s, id) else { continue };
        let Some((_, c)) = s.find_clip(id).filter(|(_, c)| !ops::locked(c)) else { continue };
        let (file_start, file_end) = file_span(c, frames);
        let to = if start { r.start.max(file_start).max(lo) } else { r.end.min(file_end).min(hi) };
        if (if start { to < c.start } else { to > c.end() })
            && let Some(c) = e.session_mut().find_clip_mut(id)
        {
            if start {
                c.trim_start_to(to)
            } else {
                c.trim_end_to(to)
            }
            trimmed += 1;
        }
    }
    Ok(json!({"trimmed": trimmed}))
}

/// Where a clip's whole source file lies on the timeline. The mixer plays `offset + rel / stretch`,
/// so the file starts `offset * stretch` before the clip and spans `frames * stretch` samples.
pub(super) fn file_span(c: &Clip, frames: Samples) -> (Samples, Samples) {
    let stretch = if c.stretch.is_finite() && c.stretch > 0.0 { c.stretch } else { 1.0 };
    let scale = |n: Samples| if (stretch - 1.0).abs() >= 1e-9 { (n as f64 * stretch).round() as Samples } else { n };
    let start = c.start.saturating_sub(scale(c.source_offset()));
    (start, start.saturating_add(scale(frames)))
}

/// How far a trim may extend an audio clip: its source length in frames, and the earliest
/// start and latest end before it would run over the clip before or after it on the playlist
/// (an extension never overwrites, like the trim tool). An overlap the clip already has with
/// a neighbour (a crossfade) is kept rather than trimmed away.
fn trim_limits(s: &Session, id: ClipId) -> Option<(Samples, Samples, Samples)> {
    let (track, c) = s.find_clip(id)?;
    let frames = c.source().and_then(|src| s.source(src)).map(|src| i64::try_from(src.frames).unwrap_or(i64::MAX))?;
    let others = || s.track(track).into_iter().flat_map(|t| t.clips()).filter(|x| x.id != id);
    let lo = others().filter(|x| x.start < c.start).map(|x| x.end()).max().map_or(Samples::MIN, |end| end.min(c.start));
    let hi = others().filter(|x| x.start > c.start).map(|x| x.start).min().map_or(Samples::MAX, |start| start.max(c.end()));
    Some((frames, lo, hi))
}

fn mute_clips(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let any_unmuted = ids.iter().any(|id| s.find_clip(*id).is_some_and(|(_, c)| !c.muted));
    for id in &ids {
        if let Some(c) = s.find_clip_mut(*id) {
            c.muted = any_unmuted;
        }
    }
    Ok(json!({"muted": any_unmuted, "clips": ids.len()}))
}

fn copy_to_new_playlist(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.copy_to_new_playlist", p)?;
    let r = range_param(e, "edit.copy_to_new_playlist", p)?;
    let s = e.session_mut();
    for t in &tracks {
        let clips = ops::copy_range(s, *t, r);
        let mut fresh = Vec::new();
        for mut c in clips {
            c.id = s.new_clip_id();
            c.start += r.start;
            fresh.push(c);
        }
        if let Some(tr) = s.track_mut(*t) {
            let name = format!("{}.{:02}", tr.name, tr.playlists.len() + 1);
            tr.playlists.push(soundcraft_model::Playlist { name, clips: fresh });
            tr.active_playlist = tr.playlists.len() - 1;
        }
    }
    Ok(json!({"tracks": tracks.len()}))
}

fn strip_silence(e: &mut Engine, p: &Value) -> Result<Value> {
    let (tracks, r, thr, min_len, (pre, post)) = super::strip_silence::strip_settings(e, "edit.strip_silence", p)?;
    let mode = match p.get("mode") {
        None => crate::io::StripMode::Strip,
        Some(Value::String(m)) => crate::io::StripMode::from_id(m).ok_or_else(|| bad("edit.strip_silence", format!("unknown mode `{m}`")))?,
        Some(_) => return Err(bad("edit.strip_silence", "mode must be strip, extract or separate")),
    };
    let names = strip_names("edit.strip_silence", p)?;
    let s = e.session_mut();
    let mut kept = 0;
    let mut named = 0;
    for t in &tracks {
        kept += crate::io::strip_silence(s, *t, r, thr, min_len, (pre, post), mode, names.is_some())?;
        if let Some(names) = &names {
            named += crate::io::name_stripped_clips(s, *t, r, names, named);
        }
    }
    Ok(json!({"clips": kept, "named": named}))
}

/// The naming scheme in the `name`, `number`, `zeros` and `suffix` params of `cmd`
/// (`edit.strip_silence`, `clip.auto_rename`), or `None` when `name` is missing or blank.
pub(super) fn strip_names(cmd: &str, p: &Value) -> Result<Option<crate::io::StripNames>> {
    use crate::io::StripNames;
    let text = |k: &str| match p.get(k) {
        None => Ok(None),
        Some(Value::String(v)) => Ok(Some(v.clone())),
        Some(_) => Err(bad(cmd, format!("`{k}` must be text"))),
    };
    let whole = |k: &str, max: u64| match p.get(k) {
        None => Ok(None),
        Some(v) => v.as_u64().filter(|n| *n <= max).map(Some).ok_or_else(|| bad(cmd, format!("`{k}` must be a whole number from 0 to {max}"))),
    };
    let (name, suffix) = (text("name")?, text("suffix")?);
    let (number, zeros) = (whole("number", StripNames::MAX_NUMBER)?, whole("zeros", StripNames::MAX_ZEROS as u64)?);
    let Some(name) = name.filter(|n| !n.trim().is_empty()) else {
        if suffix.is_some() || number.is_some() || zeros.is_some() {
            return Err(bad(cmd, "`number`, `zeros` and `suffix` need a `name`"));
        }
        return Ok(None);
    };
    let d = StripNames::default();
    let suffix = suffix.unwrap_or(d.suffix);
    let max_text = soundcraft_model::AutoName::MAX_TEXT_CHARS;
    if name.chars().count() + suffix.chars().count() > max_text {
        return Err(bad(cmd, format!("`name` and `suffix` together must be at most {max_text} characters")));
    }
    Ok(Some(StripNames { name, number: number.unwrap_or(d.number), zeros: zeros.and_then(|z| usize::try_from(z).ok()).unwrap_or(d.zeros), suffix }))
}

fn fades_create(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.fades_create";
    let adjust_existing = match p.get("adjust_existing_shape") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(id, "`adjust_existing_shape` must be boolean"))?,
    };
    let shape = match p.get("shape") {
        None => FadeShape::EqualPower,
        Some(v) => v
            .as_str()
            .and_then(FadeShape::from_id)
            .ok_or_else(|| bad("edit.fades_create", "shape must be linear|equal power|s-curve|exponential|logarithmic"))?,
    };
    if p.get("clip").is_some() || p.get("side").is_some() {
        if adjust_existing {
            return Err(bad(id, "adjusting existing crossfades requires an edit range"));
        }
        let curvature = match p.get("curvature") {
            None => 0.0,
            Some(value) => value
                .as_f64()
                .filter(|v| v.is_finite() && (-1.0..=1.0).contains(v))
                .ok_or_else(|| bad("edit.fades_create", "curvature must be a finite number from -1 to 1"))? as f32,
        };
        if ["track", "tracks", "clips", "start", "end"].iter().any(|key| p.get(key).is_some()) {
            return Err(bad("edit.fades_create", "clip fades cannot also specify tracks or an edit range"));
        }
        let id = p.get("clip").and_then(Value::as_u64).map(soundcraft_model::ClipId).ok_or_else(|| bad("edit.fades_create", "clip must be an id"))?;
        let fade_in = match str_param(p, "side") {
            Some("in") => true,
            Some("out") => false,
            _ => return Err(bad("edit.fades_create", "side must be in or out")),
        };
        let length = p
            .get("length")
            .and_then(Value::as_i64)
            .filter(|len| *len > 0)
            .ok_or_else(|| bad("edit.fades_create", "length must be a positive sample count"))?;
        let (_, clip) = e.session().find_clip(id).ok_or_else(|| bad("edit.fades_create", "clip not found"))?;
        let available = clip.length.min(clip.end().saturating_sub(clip.start));
        if available <= 0 {
            return Err(bad("edit.fades_create", "clip has no length"));
        }
        let fade = Fade { len: length.min(available), shape, curvature };
        let s = e.session_mut();
        let clip = s.find_clip_mut(id).ok_or_else(|| bad("edit.fades_create", "clip not found"))?;
        if fade_in {
            clip.fade_in = fade;
        } else {
            clip.fade_out = fade;
        }
        soundcraft_model::fade_link::make_driver(&mut s.edit, id, fade_in);
        return Ok(json!({"fades": 1}));
    }
    if p.get("curvature").is_some() {
        return Err(bad("edit.fades_create", "curvature requires a clip and side"));
    }
    let tracks = tracks_required(e, "edit.fades_create", p)?;
    let r = range_param(e, "edit.fades_create", p)?;
    let s = e.session_mut();
    let apply_fades = if adjust_existing { ops::reshape_crossfades } else { ops::create_fades };
    let n: usize = tracks.iter().map(|t| apply_fades(s, *t, r, shape)).sum();
    if n == 0 {
        let message = if adjust_existing {
            "select one or more existing crossfades"
        } else {
            "the selection must cover a clip start, end or the boundary between two clips"
        };
        return Err(bad(id, message));
    }
    Ok(json!({"fades": n}))
}

fn fades_delete(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.fades_delete", p)?;
    let r = range_param(e, "edit.fades_delete", p)?;
    let s = e.session_mut();
    let n: usize = tracks.iter().map(|t| ops::delete_fades(s, *t, r)).sum();
    Ok(json!({"deleted": n}))
}

fn fade_to(e: &mut Engine, p: &Value, to_start: bool) -> Result<Value> {
    let tracks = tracks_required(e, "edit.fade_to", p)?;
    let at = e.session().edit.selection.start;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let range = s.track(*t).and_then(|tr| {
            tr.clips()
                .iter()
                .find(|c| c.range().contains(at))
                .map(|c| if to_start { soundcraft_time::Range::new(c.start, at) } else { soundcraft_time::Range::new(at, c.end()) })
        });
        if let Some(r) = range {
            n += ops::create_fades(s, *t, r, FadeShape::EqualPower);
        }
    }
    Ok(json!({"fades": n}))
}

fn nudge_step(s: &Session, p: &Value, dir: Samples, at: Samples) -> Samples {
    let count = i64_or(p, "count", 1).clamp(1, 1000);
    let value = if bool_or(p, "next", false) { s.edit.nudge.stepped(true) } else { s.edit.nudge };
    value.step_samples(at, s.sample_rate, &s.tempo, s.frame_rate).saturating_mul(count).saturating_mul(dir)
}

fn nudge(e: &mut Engine, p: &Value) -> Result<Value> {
    let direction = if i64_or(p, "direction", 1) < 0 { -1 } else { 1 };
    let s = e.session();
    let range = s.edit.selection;
    let step = nudge_step(s, p, direction, range.start);
    if super::clip_gain_nudge::lane_active(s, p) {
        return super::clip_gain_nudge::nudge(e, step);
    }
    if let [track] = s.edit.selected_tracks.as_slice()
        && s.edit.selected_clips.is_empty()
        && p.get("clip").is_none()
        && p.get("clips").is_none()
        && let Some((outgoing, incoming, by)) = ops::shifted_crossfade(s, *track, range, step)
    {
        if by != 0 {
            let s = e.session_mut();
            for clip in [outgoing, incoming] {
                if let Some(current) = s.find_clip_mut(clip.id) {
                    *current = clip;
                }
            }
            super::tab::set_selection(s, range.shifted(by));
        }
        return Ok(json!({"moved": 0, "by": by, "crossfade": true}));
    }
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    if let [clip] = ids.as_slice()
        && let Some(by) = ops::nudge_crossfaded_clip(s, *clip, step).map_err(|why| bad("edit.nudge", why))?
    {
        shift_nudge_selection(s, by);
        return Ok(json!({"moved": usize::from(by != 0), "by": by, "crossfade": true}));
    }
    let n = if ids.is_empty() { 0 } else { ops::move_clips(s, &ids, step, &[]) };
    shift_nudge_selection(s, step);
    Ok(json!({"moved": n, "by": step}))
}

fn shift_nudge_selection(s: &mut Session, by: Samples) {
    s.edit.selection = s.edit.selection.shifted(by);
    if s.edit.selection.start < 0 {
        s.edit.selection = s.edit.selection.shifted(-s.edit.selection.start);
    }
}

fn nudge_selection(e: &mut Engine, p: &Value, direction: Samples) -> Result<Value> {
    let s = e.session();
    let range = s.edit.selection;
    let min = range.start.saturating_neg().min(0);
    let max = soundcraft_time::MAX_POSITION.saturating_sub(range.end).max(0);
    let by = nudge_step(s, p, direction, range.start).clamp(min, max);
    let selection = range.shifted(by);
    if by != 0 {
        super::tab::set_selection(e.session_mut(), selection);
    }
    Ok(json!({"selection": selection, "by": by}))
}

fn nudge_endpoint(e: &mut Engine, p: &Value, start: bool, direction: Samples) -> Result<Value> {
    let s = e.session();
    let range = s.edit.selection;
    let at = if start { range.start } else { range.end };
    let step = nudge_step(s, p, direction, at);
    let to = at.saturating_add(step);
    let selection = if start {
        soundcraft_time::Range::new(to.max(0).min(range.end), range.end)
    } else {
        soundcraft_time::Range::new(range.start, to.min(soundcraft_time::MAX_POSITION).max(range.start))
    };
    if selection != range {
        super::tab::set_selection(e.session_mut(), selection);
    }
    Ok(json!({"selection": selection}))
}

fn has_nudgeable_audio(e: &Engine) -> std::result::Result<(), String> {
    let s = e.session();
    if clip_ids_param(e, &Value::Null).iter().any(|id| s.find_clip(*id).is_some_and(|(_, c)| c.is_audio() && !ops::locked(c))) {
        Ok(())
    } else {
        Err("select an unlocked audio clip".into())
    }
}

fn nudge_clip_edge(e: &mut Engine, p: &Value, start: bool, direction: Samples) -> Result<Value> {
    let mut trimmed = 0;
    for id in clip_ids_param(e, p) {
        let s = e.session();
        let Some((_, clip)) = s.find_clip(id).filter(|(_, clip)| clip.is_audio() && !ops::locked(clip)) else {
            continue;
        };
        if clip.source().is_none_or(|source| s.source(source).is_none()) {
            continue;
        }
        let edge = if start { clip.start } else { clip.end() };
        let to = edge.saturating_add(nudge_step(s, p, direction, edge)).clamp(0, soundcraft_time::MAX_POSITION);
        // A clip-edge nudge keeps the opposite edge in place, even in Shuffle mode.
        if ops::preview_trim_edge(s, id, to, start, false).is_some_and(|bounded| bounded != edge)
            && ops::trim_clip(e.session_mut(), id, start.then_some(to), (!start).then_some(to), false).is_some()
        {
            trimmed += 1;
        }
    }
    Ok(json!({"trimmed": trimmed}))
}

fn nudge_content(e: &mut Engine, p: &Value, direction: Samples) -> Result<Value> {
    let s = e.session();
    let step = nudge_step(s, p, direction, s.edit.selection.start);
    let offsets: Vec<_> =
        clip_ids_param(e, p).into_iter().filter_map(|id| ops::nudged_source_offset(s, s.find_clip(id)?.1, step).map(|offset| (id, offset))).collect();
    if !offsets.is_empty() {
        let s = e.session_mut();
        for &(id, next) in &offsets {
            if let Some(c) = s.find_clip_mut(id)
                && let soundcraft_model::ClipContent::Audio { offset, .. } = &mut c.content
            {
                *offset = next;
            }
        }
    }
    Ok(json!({"moved": offsets.len()}))
}

/// Same-track placement at the existing start is a no-op; quantization is a separate command.
fn move_clips(e: &mut Engine, p: &Value) -> Result<Value> {
    let requested = clip_ids_param(e, p);
    if requested.is_empty() {
        return Err(bad("edit.move_clips", "no clips"));
    }
    let s = e.session();
    let grouped = super::clip_groups::move_members(s, &requested)?;
    let ids = super::loop_move_clips(s, &grouped)?;
    let spans = super::clip_groups::move_spans(s, &ids);
    let anchor = ops::first_movable(s, &requested);
    let dest = match track_param(e, "edit.move_clips", p, "track")? {
        Some(to) => ids
            .iter()
            .find_map(|c| s.find_clip(*c))
            .and_then(|(from, _)| ops::destinations(s, &ids, from, to))
            .ok_or_else(|| bad("edit.move_clips", "the clips can't land there: past the last track, or on a track that can't hold them"))?,
        None => Vec::new(),
    };
    let first = ops::first_movable(s, &ids);
    let delta = match (position_param(e, "edit.move_clips", p, "by")?, position_param(e, "edit.move_clips", p, "to")?) {
        (Some(by), _) => by,
        (None, Some(to)) => to.saturating_sub(anchor.map_or(0, |c| c.start)),
        _ => 0,
    };
    let mode = s.edit.edit_mode;
    let delta = match anchor {
        Some(_) if mode.is_grid() && p.get("to").is_some() && delta == 0 && dest.iter().all(|(from, to)| from == to) => 0,
        Some(c) if mode.is_grid() && p.get("to").is_some() => ops::grid_delta(s, c, delta, mode == EditMode::GridRelative, &ids),
        _ => delta,
    };
    let effective_delta = first.map_or(delta, |clip| delta.max(clip.start.saturating_neg()));
    let moved_range = group_move_range(s, &spans, effective_delta, &dest)?;
    let effective_delta = moved_range.map_or(effective_delta, |(_, by)| by);
    let s = e.session_mut();
    super::elastic_transfer::prepare(s, &ids, &dest)?;
    let n = if mode == EditMode::Shuffle {
        ops::shuffle_clips(s, &ids, delta, &dest).map_err(|why| bad("edit.move_clips", why))?
    } else if effective_delta == 0 && dest.iter().all(|(from, to)| from == to) {
        0
    } else {
        ops::move_clips_in_spans(s, &ids, effective_delta, &dest, &spans)
    };
    s.edit.selected_clips = ids;
    if let Some((span, _)) = moved_range
        && n > 0
    {
        s.edit.selected_tracks =
            spans.iter().map(|(track, _)| ops::lands(&dest, *track)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        s.edit.selection = span;
        if s.edit.link_timeline_edit {
            s.edit.timeline_selection = span;
        }
    }
    Ok(json!({"moved": n, "by": if mode == EditMode::Shuffle { delta } else { effective_delta }}))
}

fn group_move_range(
    s: &Session,
    spans: &[(TrackId, soundcraft_time::Range)],
    by: Samples,
    dest: &[(TrackId, TrackId)],
) -> Result<Option<(soundcraft_time::Range, Samples)>> {
    let Some(start) = spans.iter().map(|(_, r)| r.start).min() else { return Ok(None) };
    let end = spans.iter().map(|(_, r)| r.end).max().unwrap_or(start);
    if s.edit.edit_mode == EditMode::Shuffle {
        return Err(bad("edit.move_clips", "use Slip, Grid, or Spot mode to move a range-based clip group with silence"));
    }
    let by = by.clamp(-start, cmd::MAX_POSITION.saturating_sub(end).max(-start));
    if by != 0 || dest.iter().any(|(from, to)| from != to) {
        for &(track, r) in spans {
            let landing = soundcraft_time::Range::new(r.start + by, r.end + by);
            if s.track(ops::lands(dest, track)).is_some_and(|t| t.clips().iter().any(|c| ops::locked(c) && c.range().overlaps(&landing))) {
                return Err(bad("edit.move_clips", "a locked clip occupies the destination of the clip group"));
            }
        }
    }
    Ok(Some((soundcraft_time::Range::new(start + by, end + by), by)))
}

fn trim_clip(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = clip_id(p, "edit.trim_clip")?;
    let start = position_param(e, "edit.trim_clip", p, "start")?;
    let end = position_param(e, "edit.trim_clip", p, "end")?;
    if start.is_none() && end.is_none() {
        return Err(bad("edit.trim_clip", "pass `start` and/or `end`"));
    }
    let sh = shuffle(e.session());
    let c = ops::trim_clip(e.session_mut(), id, start, end, sh).ok_or_else(|| bad("edit.trim_clip", "no such clip, or it is edit-locked"))?;
    Ok(json!({"start": c.start, "end": c.end()}))
}

fn consolidate(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.consolidate", p)?;
    let r = range_param(e, "edit.consolidate", p)?;
    if r.is_empty() {
        return Err(bad("edit.consolidate", "selection is empty"));
    }
    if tracks.iter().any(|&t| ops::holds_locked(e.session(), t, r)) {
        return Err(bad("edit.consolidate", ops::LOCKED_IN_RANGE));
    }
    let midi = tracks.iter().filter(|&&t| crate::edit::consolidate_midi(e.session_mut(), t, r)).count();
    let mut n = 0;
    for t in tracks {
        if crate::io::consolidate(e, "edit.consolidate", t, r)? {
            n += 1;
        }
    }
    Ok(json!({"consolidated": n + midi}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn repeat_automation_fills_complete_cycles_and_a_bounded_partial_cycle() {
        use soundcraft_model::{AutoParam, ChannelFormat, SourceId, TrackKind};
        let mut s = Session::default();
        let source = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Pan pattern"));
        let dest = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Destination"));
        let pan = AutoParam::Pan(0);
        let pattern = s.track_mut(source).unwrap().lane_mut(&pan);
        for (at, value) in [(0, -0.8), (25, 0.4), (75, 0.7), (99, -0.2)] {
            pattern.set_point(at, value);
        }
        let pattern = pattern.clone();
        let clip = Clip::audio(s.new_clip_id(), "Audio across the selection", SourceId(1), 0, 100, 900);
        let track = s.track_mut(dest).unwrap();
        track.playlist_mut().unwrap().clips.push(clip);
        let pan_lane = track.lane_mut(&pan);
        for (at, value) in [(200, 0.9), (310, -0.9), (620, 1.0)] {
            pan_lane.set_point(at, value);
        }
        let old_pan = pan_lane.clone();
        track.lane_mut(&AutoParam::Volume).set_point(310, -18.0);
        let old_volume = track.lane(&AutoParam::Volume).unwrap().clone();
        let old_clips = track.clips().to_vec();
        s.edit.edit_mode = EditMode::Shuffle;
        let mut e = Engine::new(s);
        e.execute("edit.copy_pan_automation", &json!({"track": source.0, "start": 0, "end": 100})).unwrap();
        e.execute("edit.select", &json!({"tracks": [dest.0], "start": 250, "end": 500})).unwrap();
        assert_eq!(e.execute("edit.paste_repeat_to_fill", &json!({})).unwrap()["repeats"], 3);
        let track = e.session().track(dest).unwrap();
        assert_eq!(track.clips(), old_clips);
        assert_eq!(track.lane(&AutoParam::Volume), Some(&old_volume));
        let result = track.lane(&pan).unwrap();
        for at in 250..500 {
            let expect = pattern.value_at((at - 250) % 100, 0.0);
            assert!((result.value_at(at, 0.0) - expect).abs() < 1e-6, "wrong pan at {at}");
        }
        for at in (200..250).chain(500..621) {
            assert!((result.value_at(at, 0.0) - old_pan.value_at(at, 0.0)).abs() < 1e-6, "changed outside fill at {at}");
        }
        assert!(result.points.iter().any(|p| p.at == 499));
        assert!(e.undo());
        assert_eq!(e.session().track(dest).unwrap().lane(&pan), Some(&old_pan));
    }

    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, TrackId, TrackKind};

    #[test]
    fn targeted_fade_curvature_saves_reopens_and_undoes_without_changing_lengths() {
        for side in ["in", "out"] {
            let mut e = crate::demo::demo_engine();
            let clip = e.session().track_by_name("Kick").unwrap().clips()[0].clone();
            e.execute("edit.fades_create", &json!({"clip": clip.id.0, "side": side, "length": clip.length / 2, "shape": "s-curve"})).unwrap();
            let before = e.session().clone();
            let undo_len = e.undo_history().len();
            e.execute(
                "edit.fades_create",
                &json!({"clip": clip.id.0, "side": side, "length": clip.length / 2, "shape": "s-curve", "curvature": -0.65}),
            )
            .unwrap();
            let mut expected = before.clone();
            let c = expected.find_clip_mut(clip.id).unwrap();
            if side == "in" {
                c.fade_in.curvature = -0.65;
            } else {
                c.fade_out.curvature = -0.65;
            }
            assert_eq!(e.session(), &expected);
            let reopened = Session::from_json(&e.session().to_json().unwrap()).unwrap();
            let reopened = reopened.find_clip(clip.id).unwrap().1;
            let stored = expected.find_clip(clip.id).unwrap().1;
            assert_eq!(reopened.fade_in, stored.fade_in);
            assert_eq!(reopened.fade_out, stored.fade_out);
            assert_eq!(e.undo_history().len(), undo_len + 1);
            assert!(e.undo());
            assert_eq!(e.session(), &before);
            assert!(e.redo());
            assert_eq!(e.session(), &expected);
        }
    }

    #[test]
    fn targeted_fades_fill_only_the_requested_side_and_undo_once() {
        for side in ["in", "out"] {
            let mut e = crate::demo::demo_engine();
            let clip = e.session().track_by_name("Kick").unwrap().clips()[0].clone();
            e.execute("edit.select_none", &json!({})).unwrap();
            let before = e.session().clone();
            let undo_len = e.undo_history().len();
            assert_eq!(
                e.execute("edit.fades_create", &json!({"clip": clip.id.0, "side": side, "length": i64::MAX, "shape": "s-curve"})).unwrap(),
                json!({"fades": 1})
            );
            let mut expected = before.clone();
            let c = expected.find_clip_mut(clip.id).unwrap();
            let fade = Fade { len: clip.length, shape: FadeShape::SCurve, curvature: 0.0 };
            if side == "in" {
                c.fade_in = fade;
            } else {
                c.fade_out = fade;
            }
            assert_eq!(e.session(), &expected);
            assert_eq!(e.undo_history().len(), undo_len + 1);
            assert!(e.undo());
            assert_eq!(e.session(), &before);
            assert!(e.redo());
            assert_eq!(e.session(), &expected);
        }
    }

    #[test]
    fn targeted_fades_reject_invalid_parameters_without_an_edit() {
        let mut e = crate::demo::demo_engine();
        let id = e.session().track_by_name("Kick").unwrap().clips()[0].id.0;
        for params in [
            json!({"clip": id, "side": "in"}),
            json!({"clip": id, "length": 10}),
            json!({"side": "out", "length": 10}),
            json!({"clip": "bad", "side": "in", "length": 10}),
            json!({"clip": u64::MAX, "side": "in", "length": 10}),
            json!({"clip": id, "side": "bad", "length": 10}),
            json!({"clip": id, "side": "in", "length": 0}),
            json!({"clip": id, "side": "in", "length": -1}),
            json!({"clip": id, "side": "in", "length": 1.5}),
            json!({"clip": id, "side": "in", "length": "10"}),
            json!({"clip": id, "side": "in", "length": u64::MAX}),
            json!({"clip": id, "side": "in", "length": 10, "shape": "bad"}),
            json!({"clip": id, "side": "in", "length": 10, "shape": null}),
            json!({"clip": id, "side": "in", "length": 10, "start": 0}),
            json!({"clip": id, "side": "in", "length": 10, "end": 100}),
            json!({"clip": id, "side": "in", "length": 10, "tracks": []}),
            json!({"clip": id, "side": "in", "length": 10, "curvature": 2}),
            json!({"clip": id, "side": "in", "length": 10, "curvature": -2}),
            json!({"clip": id, "side": "in", "length": 10, "curvature": 1e100}),
            json!({"clip": id, "side": "in", "length": 10, "curvature": null}),
            json!({"clip": id, "side": "in", "length": 10, "curvature": "0.5"}),
            json!({"start": 0, "end": 100, "curvature": 0.5}),
        ] {
            let before = e.session().clone();
            let history = e.undo_history();
            assert!(e.execute("edit.fades_create", &params).is_err(), "{params}");
            assert_eq!(e.session(), &before, "{params}");
            assert_eq!(e.undo_history(), history, "{params}");
        }
        e.session_mut().find_clip_mut(soundcraft_model::ClipId(id)).unwrap().length = 0;
        let before = e.session().clone();
        assert!(e.execute("edit.fades_create", &json!({"clip": id, "side": "in", "length": 1})).is_err());
        assert_eq!(e.session(), &before);
    }

    #[test]
    fn range_fades_refuse_a_shape_that_is_not_a_shape_name() {
        for shape in [json!("bad"), json!(null), json!(true), json!(1)] {
            let (mut e, t, _) = trim_session(&[(0, 10_000, 0), (10_000, 10_000, 10_000)]);
            let before = e.session().clone();
            let history = e.undo_history();
            let params = json!({"tracks": [t], "start": 9_500, "end": 10_500, "shape": shape});
            assert!(e.execute("edit.fades_create", &params).is_err(), "{params}");
            assert_eq!(e.session(), &before, "{params}");
            assert_eq!(e.undo_history(), history, "{params}");
        }
    }

    #[test]
    fn targeted_fades_support_one_sample_clips() {
        let mut e = crate::demo::demo_engine();
        let id = e.session().track_by_name("Kick").unwrap().clips()[0].id;
        e.session_mut().find_clip_mut(id).unwrap().length = 1;
        for side in ["in", "out"] {
            e.execute("edit.fades_create", &json!({"clip": id.0, "side": side, "length": 1})).unwrap();
            let clip = e.session().find_clip(id).unwrap().1;
            assert_eq!(if side == "in" { clip.fade_in.len } else { clip.fade_out.len }, 1);
        }
    }

    #[test]
    fn grouped_automation_range_expands_only_to_automation_views() {
        let mut e = Engine::default();
        let ids = e.execute("track.new", &json!({"count": 3})).unwrap()["tracks"].clone();
        e.execute("track.view", &json!({"track": ids[0], "view": "volume"})).unwrap();
        e.execute("track.view", &json!({"track": ids[1], "view": "pan"})).unwrap();
        let group = e.execute("track.group", &json!({"tracks": ids})).unwrap()["group"].clone();
        let history = e.undo_history();
        let automation = e.execute("edit.select", &json!({"track": ids[0], "start": 100, "end": 400})).unwrap();
        assert_eq!(automation["tracks"], json!([ids[0], ids[1]]));
        assert_eq!(e.session().edit.selection, soundcraft_time::Range::new(100, 400));
        let waveform = e.execute("edit.select", &json!({"track": ids[2], "start": 600, "end": 900})).unwrap();
        assert_eq!(waveform["tracks"], ids);
        assert_eq!(e.session().edit.selection, soundcraft_time::Range::new(600, 900));

        assert_eq!(e.execute("edit.select", &json!({"tracks": [ids[0]]})).unwrap()["tracks"], ids);
        assert_eq!(e.execute("edit.select", &json!({"track": ids[0], "start": 100, "end": 400, "exact": true})).unwrap()["tracks"], json!([ids[0]]));
        assert_eq!(e.undo_history(), history);
        e.execute("track.group_toggle", &json!({"group": group})).unwrap();
        assert_eq!(e.execute("edit.select", &json!({"track": ids[0], "start": 100, "end": 400})).unwrap()["tracks"], json!([ids[0]]));
    }

    #[test]
    fn selecting_what_is_already_selected_leaves_the_document_alone() {
        let mut e = Engine::default();
        let ids = e.execute("track.new", &json!({"count": 2})).unwrap()["tracks"].clone();
        let sel = json!({"tracks": [ids[0]], "start": 100, "end": 200});
        e.execute("edit.select", &sel).unwrap();
        let rev = e.revision;
        assert_eq!(e.execute("edit.select", &sel).unwrap()["tracks"], json!([ids[0]]));
        assert_eq!(e.revision, rev);
        e.execute("edit.select", &json!({"tracks": [ids[0]], "start": 100, "end": 300})).unwrap();
        assert_ne!(e.revision, rev);
    }

    fn keys() -> (Engine, TrackId, impl Fn(i64) -> i64) {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let (tempo, sr) = (e.session().tempo.clone(), e.session().sample_rate);
        (e, t, move |q| tempo.tick_to_samples(q * soundcraft_time::TICKS_PER_QUARTER, sr))
    }

    fn note(start: i64, length: i64, pitch: u8) -> soundcraft_midi::Note {
        let q = soundcraft_time::TICKS_PER_QUARTER;
        soundcraft_midi::Note { pitch, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: start * q, length: length * q }
    }

    #[test]
    fn consolidating_an_empty_midi_selection_makes_an_empty_clip() {
        let (mut e, t, at) = keys();
        e.execute("edit.select", &json!({"tracks": [t.0], "start": at(4), "end": at(12)})).unwrap();
        assert_eq!(e.execute("edit.consolidate", &json!({})).unwrap()["consolidated"], 1);
        let clips = e.session().track(t).unwrap().clips().to_vec();
        assert_eq!(clips.iter().map(|c| (c.start, c.end())).collect::<Vec<_>>(), vec![(at(4), at(12))]);
        assert!(matches!(&clips[0].content, ClipContent::Midi { sequence } if sequence.notes.is_empty()));
    }

    #[test]
    fn consolidating_midi_merges_the_clips_as_they_sound() {
        let (mut e, t, at) = keys();
        let s = e.session_mut();
        let cc = soundcraft_midi::CtrlEvent { tick: 0, channel: 0, kind: soundcraft_midi::CtrlKind::Cc(1), value: 64 };
        let a = soundcraft_midi::Sequence { notes: vec![note(0, 1, 60), note(3, 2, 62), note(5, 1, 63)], ..Default::default() };
        let b = soundcraft_midi::Sequence { notes: vec![note(0, 1, 64)], ..Default::default() };
        let c = soundcraft_midi::Sequence { notes: vec![note(1, 1, 65)], ctrls: vec![cc], ..Default::default() };
        for (start, end, seq, muted) in [(0, 4, a, false), (6, 8, b, true), (8, 12, c, false)] {
            let id = s.new_clip_id();
            let mut clip = Clip::midi(id, "Keys", at(start), at(end) - at(start), seq);
            clip.muted = muted;
            ops::place_clip(s, t, clip);
        }
        e.execute("edit.select", &json!({"tracks": [t.0], "start": at(2), "end": at(10)})).unwrap();
        e.execute("edit.consolidate", &json!({})).unwrap();
        let clips = e.session().track(t).unwrap().clips().to_vec();
        assert_eq!(clips.iter().map(|c| (c.start, c.end())).collect::<Vec<_>>(), vec![(0, at(2)), (at(2), at(10)), (at(10), at(12))]);
        let ClipContent::Midi { sequence } = &clips[1].content else { panic!("not MIDI") };
        assert_eq!(sequence.notes, vec![note(1, 1, 62), note(7, 1, 65)]);
        assert_eq!(sequence.ctrls, vec![soundcraft_midi::CtrlEvent { tick: 6 * soundcraft_time::TICKS_PER_QUARTER, ..cc }]);
    }

    /// A 60,000-frame source with `clips` placed on one track as (start, length, source offset).
    fn trim_session(clips: &[(Samples, Samples, Samples)]) -> (Engine, TrackId, Vec<ClipId>) {
        use soundcraft_model::{ChannelFormat, Clip, TrackKind};
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let buf = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 60_000]] };
        let src = crate::io::add_source(&mut s, "src", buf, None, soundcraft_model::FileFormat::Wav);
        let mut ids = Vec::new();
        for &(start, len, off) in clips {
            let id = s.new_clip_id();
            ops::place_clip(&mut s, t, Clip::audio(id, "c", src, off, start, len));
            ids.push(id);
        }
        (Engine::new(s), t, ids)
    }

    fn bounds(e: &Engine, t: TrackId) -> Vec<(Samples, Samples, Samples)> {
        e.session().track(t).unwrap().clips().iter().map(|c| (c.start, c.end(), c.source_offset())).collect()
    }

    #[test]
    fn nudge_clip_edges_uses_the_nudge_value_and_preserves_the_other_edge_and_pcm() {
        use soundcraft_model::SourceAudio;
        use soundcraft_time::Range;
        use std::sync::Arc;
        let (mut e, track, ids) = trim_session(&[(20_000, 10_000, 5_000)]);
        let clip = ids[0].0;
        let session = e.session_mut();
        let source = session.sources[0].id;
        let samples = (0..60_000).map(|index| (index % 263) as f32 / 263.0 - 0.5).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![samples] };
        session.pool.insert(source, Arc::new(SourceAudio::new(audio)));
        e.execute("view.nudge", &json!({"value": {"samples": 1_000}})).unwrap();
        e.execute("edit.mode", &json!({"mode": "shuffle"})).unwrap();
        e.execute("edit.select", &json!({"tracks": [track.0], "start": 20_000, "end": 30_000})).unwrap();
        let shared = Range::new(22_000, 29_000);
        let pcm = soundcraft_mix::render_clips(e.session(), track, shared);
        assert!(pcm[0].windows(2).any(|pair| pair[0] != pair[1]));
        let snapshot = e.session().clone();
        assert_eq!(e.execute("edit.nudge_clip_start_earlier", &json!({})).unwrap()["trimmed"], 1);
        assert_eq!(bounds(&e, track), [(19_000, 30_000, 4_000)]);
        assert_eq!(e.session().edit.selection, snapshot.edit.selection);
        assert_eq!(soundcraft_mix::render_clips(e.session(), track, shared), pcm);
        assert!(e.undo());
        assert_eq!(e.session(), &snapshot);
        e.execute("edit.nudge_clip_start_later", &json!({"clip": clip, "count": 2})).unwrap();
        assert_eq!(bounds(&e, track), [(22_000, 30_000, 7_000)]);
        e.execute("edit.nudge_clip_end_earlier", &json!({"clip": clip})).unwrap();
        assert_eq!(bounds(&e, track), [(22_000, 29_000, 7_000)]);
        assert_eq!(soundcraft_mix::render_clips(e.session(), track, shared), pcm);
        e.execute("edit.nudge_clip_start_earlier", &json!({"clip": clip, "count": 1_000})).unwrap();
        e.execute("edit.nudge_clip_end_later", &json!({"clip": clip, "count": 1_000})).unwrap();
        assert_eq!(bounds(&e, track), [(15_000, 75_000, 0)]);
        let undo = e.undo_history().len();
        assert_eq!(e.execute("edit.nudge_clip_end_later", &json!({"clip": clip})).unwrap()["trimmed"], 0);
        assert_eq!(e.undo_history().len(), undo);
    }

    #[test]
    fn nudge_clip_edge_respects_stretched_media_neighbors_and_locked_clips() {
        let (mut e, track, ids) = trim_session(&[(20_000, 10_000, 5_000), (40_000, 10_000, 0)]);
        e.session_mut().find_clip_mut(ids[0]).unwrap().stretch = 2.0;
        e.execute("view.nudge", &json!({"value": {"samples": 10_000}})).unwrap();
        e.execute("clip.edit_lock", &json!({"clip": ids[1].0})).unwrap();
        let clips = json!({"clips": [ids[0].0, ids[1].0], "count": 100});
        assert_eq!(e.execute("edit.nudge_clip_start_earlier", &clips).unwrap()["trimmed"], 1);
        assert_eq!(bounds(&e, track), [(10_000, 30_000, 0), (40_000, 50_000, 0)]);
        assert_eq!(e.execute("edit.nudge_clip_end_later", &clips).unwrap()["trimmed"], 1);
        assert_eq!(bounds(&e, track), [(10_000, 40_000, 0), (40_000, 50_000, 0)]);
    }

    #[test]
    fn converting_edit_ranges_and_clip_objects_respects_overlap_policy_and_keeps_material() {
        use soundcraft_time::Range;
        for linked in [false, true] {
            let (mut e, track, ids) = trim_session(&[(160, 60, 20), (250, 70, 100), (410, 70, 180), (500, 30, 250)]);
            let s = e.session_mut();
            let timeline = Range::new(700, 900);
            s.edit.timeline_selection = timeline;
            s.edit.link_timeline_edit = linked;
            s.edit.playhead = 120;
            let source = s.find_clip(ids[0]).unwrap().1.source().unwrap();
            let outside_focus = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Other track"));
            let other_id = s.new_clip_id();
            ops::place_clip(s, outside_focus, Clip::audio(other_id, "Other clip", source, 0, 230, 35));
            let before = e.session_arc();
            let undo = e.undo_history().len();

            for (command, expected_ids, expected_range) in [
                ("edit.select_contained_clips", &ids[1..3], Range::new(250, 480)),
                ("edit.select_overlapping_clips", &ids[..3], Range::new(160, 480)),
            ] {
                e.execute("edit.select", &json!({"tracks": [track.0], "start": 200, "end": 500, "exact": true})).unwrap();
                e.execute(command, &json!({})).unwrap();
                assert_eq!(e.session().edit.selected_clips, expected_ids);
                assert_eq!(e.session().edit.selected_tracks, [track]);

                e.execute("edit.clips_to_range", &json!({})).unwrap();
                let after = e.session();
                assert!(after.edit.selected_clips.is_empty());
                assert_eq!(after.edit.selection, expected_range);
                assert_eq!(after.edit.timeline_selection, if linked { expected_range } else { timeline });
                assert_eq!(after.edit.selected_tracks, [track]);
                assert_eq!(after.edit.playhead, before.edit.playhead);
                assert_eq!(after.tracks, before.tracks);
                assert_eq!(e.undo_history().len(), undo);
            }
        }
    }

    #[test]
    fn nudging_an_edit_endpoint_moves_one_frame_and_stops_at_the_other_endpoint() {
        use soundcraft_time::{FrameRate, GridValue, Range, TimecodeValue};

        for linked in [false, true] {
            let (mut e, track, _) = trim_session(&[(0, 30_000, 0)]);
            let s = e.session_mut();
            s.frame_rate = FrameRate::Fps25;
            s.edit.nudge = GridValue::Timecode(TimecodeValue::Frame);
            s.edit.link_timeline_edit = linked;
            let timeline = Range::new(40_000, 42_000);
            s.edit.timeline_selection = timeline;
            let frame = s.frame_rate.samples_at_frame(1, s.sample_rate);
            let before = e.session_arc();
            let undo = e.undo_history().len();
            let original = json!({"tracks": [track.0], "start": 2 * frame, "end": 5 * frame});
            for (command, count, start, end) in [
                ("edit.nudge_start_later", 1, 3, 5),
                ("edit.nudge_start_earlier", 1, 1, 5),
                ("edit.nudge_end_earlier", 1, 2, 4),
                ("edit.nudge_end_later", 1, 2, 6),
                ("edit.nudge_start_later", 10, 5, 5),
                ("edit.nudge_end_earlier", 10, 2, 2),
            ] {
                e.execute("edit.select", &original).unwrap();
                let expected = Range::new(start * frame, end * frame);
                assert_eq!(e.execute(command, &json!({"count": count})).unwrap()["selection"], json!(expected));
                let after = e.session();
                assert_eq!(after.edit.selection, expected);
                assert_eq!(after.edit.timeline_selection, if linked { expected } else { timeline });
                assert_eq!(after.edit.selected_tracks, [track]);
                assert_eq!(after.edit.playhead, before.edit.playhead);
                assert_eq!(after.tracks, before.tracks);
                assert_eq!(e.undo_history().len(), undo);
            }
        }
    }

    #[test]
    fn copying_an_endpoint_between_unlinked_ranges_leaves_the_other_three_fixed() {
        use soundcraft_time::Range;

        let (mut e, track, _) = trim_session(&[(0, 300, 0)]);
        e.execute("options.link_timeline_edit", &json!({"value": false})).unwrap();
        let before = e.session_arc();
        let undo = e.undo_history().len();
        for pair in [
            [
                ("edit.copy_edit_end_to_timeline", Range::new(30, 50), Range::new(10, 50)),
                ("edit.copy_timeline_start_to_edit", Range::new(10, 50), Range::new(10, 50)),
            ],
            [
                ("edit.copy_edit_start_to_timeline", Range::new(30, 50), Range::new(30, 80)),
                ("edit.copy_timeline_end_to_edit", Range::new(30, 80), Range::new(30, 80)),
            ],
        ] {
            e.execute("edit.select", &json!({"tracks": [track.0], "start": 30, "end": 50})).unwrap();
            e.execute("edit.select_timeline", &json!({"start": 10, "end": 80})).unwrap();
            for (command, edit_range, timeline_range) in pair {
                assert_eq!(e.execute(command, &json!({})).unwrap()["copied"], true);
                let s = e.session();
                assert_eq!(s.edit.selection, edit_range);
                assert_eq!(s.edit.timeline_selection, timeline_range);
                assert_eq!(s.edit.selected_tracks, [track]);
                assert_eq!(s.edit.playhead, before.edit.playhead);
                assert_eq!(s.tracks, before.tracks);
                assert_eq!(e.undo_history().len(), undo);
            }
        }

        e.execute("edit.select", &json!({"start": 100, "end": 150})).unwrap();
        e.execute("edit.select_timeline", &json!({"start": 10, "end": 50})).unwrap();
        let crossing = e.session_arc();
        for command in ["edit.copy_edit_start_to_timeline", "edit.copy_timeline_end_to_edit"] {
            assert_eq!(e.execute(command, &json!({})).unwrap()["copied"], false);
            assert_eq!(e.session(), crossing.as_ref());
        }
        e.execute("options.link_timeline_edit", &json!({"value": true})).unwrap();
        assert!(e.execute("edit.copy_edit_end_to_timeline", &json!({})).is_err());
    }

    #[test]
    fn nudging_audio_contents_moves_the_transient_with_fixed_bounds_and_stops_at_both_source_edges() {
        use soundcraft_model::FileFormat;
        use soundcraft_time::GridValue;

        for stretch in [1.0_f64, 2.0] {
            let mut s = Session::default();
            s.edit.nudge = GridValue::Samples(10);
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source nudge"));
            let mut samples = vec![0.0; 128];
            samples[36] = 1.0;
            let sample_rate = s.sample_rate.hz();
            let source =
                crate::io::add_source(&mut s, "Transient", craft_audio::AudioBuffer { sample_rate, channels: vec![samples] }, None, FileFormat::Wav);
            let id = s.new_clip_id();
            let mut clip = Clip::audio(id, "Trimmed", source, 20, 100, 50);
            clip.stretch = stretch;
            ops::place_clip(&mut s, track, clip);
            let peak = |s: &Session| {
                let mut audio = [[0.0; 2]; 50];
                soundcraft_mix::render_scrub_span(s, track, 100, 150, &mut audio);
                let (at, frame) = audio.iter().enumerate().max_by(|(_, a), (_, b)| a[0].total_cmp(&b[0])).unwrap();
                assert!(frame[0] > 0.0);
                at as i64
            };
            let mut e = Engine::new(s);
            e.execute("edit.select", &json!({"tracks": [track.0], "start": 100, "end": 150})).unwrap();
            let before = e.session().clone();
            let original_peak = peak(&before);
            let undo = e.undo_history().len();
            let source_step = (10.0 / stretch) as i64;

            for (command, distance) in [("edit.nudge_content_right", 10_i64), ("edit.nudge_content_left", -10)] {
                assert_eq!(e.execute(command, &json!({})).unwrap()["moved"], 1);
                let actual = e.session();
                let offset = 20 - distance.signum() * source_step;
                assert_eq!(bounds(&e, track), vec![(100, 150, offset)]);
                assert_eq!(peak(actual), original_peak + distance);
                assert_eq!(actual.edit, before.edit);
                assert_eq!(e.undo_history().len(), undo + 1);
                assert!(e.undo());
                assert_eq!(e.session(), &before);
            }

            let last = 128 - (50.0 / stretch) as i64;
            for (command, edge) in [("edit.nudge_content_left", last), ("edit.nudge_content_right", 0)] {
                assert_eq!(e.execute(command, &json!({"count": 100})).unwrap()["moved"], 1);
                assert_eq!(bounds(&e, track), vec![(100, 150, edge)]);
                let undo = e.undo_history().len();
                assert_eq!(e.execute(command, &json!({})).unwrap()["moved"], 0);
                assert_eq!(e.undo_history().len(), undo);
                assert_eq!(bounds(&e, track), vec![(100, 150, edge)]);
            }
        }
    }

    #[test]
    fn front_layer_clear_reveals_the_bed_while_regular_clear_removes_its_audio() {
        use soundcraft_model::{ChannelFormat, FileFormat, TrackKind};
        use soundcraft_time::Range;
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Layered audio"));
        let rate = s.sample_rate.hz();
        let mut make_clip = |name, sample, start| {
            let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![sample; 12_000]] };
            let src = crate::io::add_source(&mut s, name, audio, None, FileFormat::Wav);
            Clip::audio(s.new_clip_id(), name, src, 0, start, 12_000)
        };
        let foreground = make_clip("Foreground", 0.5, 0);
        let bed = make_clip("Bed", 0.25, 2_000);
        s.track_mut(track).and_then(soundcraft_model::Track::playlist_mut).unwrap().clips = vec![foreground.clone(), bed.clone()];
        let range = Range::new(4_000, 8_000);
        let mut e = Engine::new(s);
        // The foreground starts first, so the edit must honor layer order instead of the latest start.
        e.execute("clip.bring_to_front", &json!({"clips": [foreground.id]})).unwrap();
        e.execute("edit.select", &json!({"tracks": [track], "start": range.start, "end": range.end})).unwrap();
        e.execute("edit.mode", &json!({"mode": "shuffle"})).unwrap();
        let before = e.session().clone();
        let undo_len = e.undo_history().len();
        assert_eq!(e.execute("edit.clear_front_layer", &json!({})).unwrap()["removed"], 1);
        let changed = e.session();
        let clips = changed.track(track).unwrap().clips();
        assert_eq!(clips[0], bed);
        assert_eq!(changed.edit.selection, range);
        assert_eq!(clips[1].range(), Range::new(foreground.start, range.start));
        assert_eq!(clips[2].range(), Range::new(range.end, foreground.end()));
        assert_eq!(clips[2].source_offset(), range.end);
        assert!(soundcraft_mix::render_clips(changed, track, range)[0].iter().all(|&v| v == 0.25));
        assert_eq!(e.undo_history().len(), undo_len + 1);
        assert!(e.undo());
        assert_eq!(e.session(), &before);

        e.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
        assert_eq!(e.execute("edit.clear", &json!({})).unwrap()["removed"], 2);
        assert!(soundcraft_mix::render_clips(e.session(), track, range)[0].iter().all(|&v| v == 0.0));
    }

    #[test]
    fn separate_can_number_ordinary_pieces_without_changing_the_source() {
        let (mut e, track, ids) = trim_session(&[(0, 10_000, 0), (20_000, 10_000, 20_000)]);
        e.session_mut().find_clip_mut(ids[1]).unwrap().name = "c-01".into();
        let before = e.session().clone();
        let params = json!({"tracks": [track.0], "start": 2_000, "end": 6_000, "number_pieces": true});
        assert_eq!(e.execute("edit.separate", &params).unwrap()["separated"], 2);
        let clips = e.session().track(track).unwrap().clips();
        let numbers = clips[..3].iter().map(|c| c.name.strip_prefix("c-").unwrap().parse::<usize>().unwrap()).collect::<Vec<_>>();
        assert!(numbers[0] > 1, "an existing number is reserved");
        assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]), "pieces are numbered in timeline order");
        assert_eq!(clips[3], before.track(track).unwrap().clips()[1]);
        let source = before.find_clip(ids[0]).unwrap().1.source();
        assert!(clips[..3].iter().all(|c| c.source() == source));
        assert_eq!(e.session().sources, before.sources);
        assert!(e.undo());
        assert_eq!(e.session(), &before);

        let params = json!({"tracks": [track.0], "start": 2_000, "end": 6_000, "number_pieces": false});
        assert_eq!(e.execute("edit.separate", &params).unwrap()["separated"], 2);
        assert!(e.session().track(track).unwrap().clips()[..3].iter().all(|c| c.name == "c"));
    }

    #[test]
    fn trim_to_file_boundaries_stops_at_the_neighbours() {
        let (mut e, t, ids) = trim_session(&[(0, 10_000, 0), (20_000, 10_000, 20_000), (40_000, 5_000, 0)]);
        e.execute("edit.trim_to_file_boundaries", &json!({"clips": [ids[1].0]})).unwrap();
        assert_eq!(bounds(&e, t), vec![(0, 10_000, 0), (10_000, 40_000, 10_000), (40_000, 45_000, 0)]);
    }

    /// A lone stretched clip (start 20,000, length 10,000, source offset 5,000) over the 60,000-frame source.
    fn stretched_trim_session(stretch: f64) -> (Engine, TrackId, Vec<ClipId>) {
        let (mut e, t, ids) = trim_session(&[(20_000, 10_000, 5_000)]);
        if let Some(c) = e.session_mut().find_clip_mut(ids[0]) {
            c.stretch = stretch;
        }
        (e, t, ids)
    }

    #[test]
    fn trim_to_file_boundaries_covers_the_whole_stretched_file() {
        let (mut e, t, ids) = stretched_trim_session(2.0);
        e.execute("edit.trim_to_file_boundaries", &json!({"clips": [ids[0].0]})).unwrap();
        let (start, end, offset) = bounds(&e, t)[0];
        assert_eq!(offset, 0, "the clip starts at the file start");
        assert!(((end - start) as f64 / 2.0 - 60_000.0).abs() <= 1.0, "it plays every file frame: {start}..{end}");
    }

    #[test]
    fn trim_to_fill_selection_stops_at_the_stretched_file() {
        let (mut e, t, ids) = stretched_trim_session(2.0);
        e.execute("edit.trim_to_fill_selection", &json!({"clips": [ids[0].0], "start": 0, "end": 500_000})).unwrap();
        let (start, end, offset) = bounds(&e, t)[0];
        assert_eq!(offset, 0);
        assert!(((end - start) as f64 / 2.0 - 60_000.0).abs() <= 1.0, "a wider selection stops at the file: {start}..{end}");
    }

    #[test]
    fn trim_to_fill_selection_stops_at_the_neighbours() {
        let (mut e, t, ids) = trim_session(&[(0, 10_000, 0), (20_000, 10_000, 20_000), (40_000, 5_000, 0)]);
        e.execute("edit.trim_to_fill_selection", &json!({"clips": [ids[1].0], "start": 5_000, "end": 45_000})).unwrap();
        assert_eq!(bounds(&e, t), vec![(0, 10_000, 0), (10_000, 40_000, 10_000), (40_000, 45_000, 0)]);
    }

    #[test]
    fn one_sided_trim_fills_a_selected_gap_from_its_chosen_clip() {
        for (cmd, changed) in [("edit.trim_end_to_fill_selection", 0), ("edit.trim_start_to_fill_selection", 1)] {
            let (mut e, track, _) = trim_session(&[(0, 10_000, 0), (20_000, 10_000, 20_000)]);
            e.execute("edit.select", &json!({"tracks": [track.0], "start": 10_000, "end": 20_000})).unwrap();
            let before = e.session().clone();
            let original = bounds(&e, track);

            assert_eq!(e.execute(cmd, &json!({})).unwrap()["trimmed"], 1);
            let after = bounds(&e, track);
            assert_eq!(after[0].1, after[1].0, "the gap should close");
            assert_eq!(after[1 - changed], original[1 - changed], "the opposite clip should stay in place");
            assert_eq!(after[0].0, original[0].0);
            assert_eq!(after[1].1, original[1].1);
            assert!(e.undo());
            assert_eq!(e.session(), &before);
        }
    }

    #[test]
    fn one_sided_trim_stops_when_the_source_handle_runs_out() {
        let (mut e, track, ids) = trim_session(&[(0, 10_000, 48_000), (20_000, 10_000, 2_000)]);
        let range = json!({"start": 10_000, "end": 20_000, "clip": ids[0].0});
        e.execute("edit.trim_end_to_fill_selection", &range).unwrap();
        assert_eq!(bounds(&e, track), vec![(0, 12_000, 48_000), (20_000, 30_000, 2_000)]);
        let range = json!({"start": 10_000, "end": 20_000, "clip": ids[1].0});
        e.execute("edit.trim_start_to_fill_selection", &range).unwrap();
        assert_eq!(bounds(&e, track), vec![(0, 12_000, 48_000), (18_000, 30_000, 0)]);
    }

    #[test]
    fn trims_without_neighbours_expand_fully() {
        let (mut e, t, ids) = trim_session(&[(20_000, 10_000, 20_000)]);
        e.execute("edit.trim_to_file_boundaries", &json!({"clips": [ids[0].0]})).unwrap();
        assert_eq!(bounds(&e, t), vec![(0, 60_000, 0)]);
        let (mut e, t, ids) = trim_session(&[(20_000, 10_000, 20_000)]);
        e.execute("edit.trim_to_fill_selection", &json!({"clips": [ids[0].0], "start": 5_000, "end": 45_000})).unwrap();
        assert_eq!(bounds(&e, t), vec![(5_000, 45_000, 5_000)]);
    }

    #[test]
    fn a_selection_abutting_the_splice_crossfades_only_on_its_side() {
        use soundcraft_model::{FadeShape, FileFormat};
        use soundcraft_time::Range;

        const SPLICE: Samples = 10_000;
        for (pre, short_handle) in [(true, false), (false, false), (true, true), (false, true)] {
            let a_offset = if !pre && short_handle { 49_800 } else { 0 };
            let b_offset = if pre && short_handle { 200 } else { 4_000 };
            let (mut e, track, ids) = trim_session(&[(0, SPLICE, a_offset), (SPLICE, SPLICE, b_offset)]);
            let s = e.session_mut();
            let source = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.75; 20_000]] };
            let incoming = crate::io::add_source(s, "Incoming fixture", source, None, FileFormat::Wav);
            s.find_clip_mut(ids[1]).unwrap().content = ClipContent::Audio { source: incoming, offset: b_offset };
            let before = e.session_arc();
            let request = if pre { Range::new(SPLICE - 1_000, SPLICE) } else { Range::new(SPLICE, SPLICE + 1_000) };
            let size = if short_handle { 200 } else { 1_000 };
            let overlap = if pre { Range::new(SPLICE - size, SPLICE) } else { Range::new(SPLICE, SPLICE + size) };
            let (a, b) = ops::preview_crossfade(e.session(), track, request, FadeShape::Linear).unwrap();
            assert_eq!(a.range().intersect(&b.range()), Some(overlap));
            assert_eq!((a.fade_out.len, b.fade_in.len), (size, size));
            assert_eq!((a.start, b.end(), a.source_offset()), (0, SPLICE * 2, a_offset));
            assert_eq!(b.source_offset(), b_offset - if pre { size } else { 0 });
            assert_eq!(e.session(), before.as_ref());

            let undo = e.undo_history().len();
            e.execute("edit.fades_create", &json!({"tracks": [track.0], "start": request.start, "end": request.end, "shape": "linear"})).unwrap();
            assert_eq!(e.session().track(track).unwrap().clips(), &[a, b]);
            let around = Range::new(overlap.start - 1, overlap.end + 1);
            let rendered = soundcraft_mix::render_clips(e.session(), track, around);
            assert_eq!(rendered[0][0], 0.25);
            assert!((rendered[0][1 + (size / 2) as usize] - 0.5).abs() < 0.01);
            assert_eq!(*rendered[0].last().unwrap(), 0.75);
            assert_eq!(e.undo_history().len(), undo + 1);
            assert!(e.undo());
            assert_eq!(e.session(), before.as_ref());
        }
    }

    #[test]
    fn separating_through_a_crossfade_keeps_both_sources_and_the_summed_transition() {
        use soundcraft_model::{ChannelFormat, FadeShape, FileFormat, TrackKind};
        use soundcraft_time::Range;

        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Crossfade"));
        let rate = s.sample_rate.hz();
        let pcm = (0..1_800).map(|i| if i < 800 { 0.5 } else { -0.22 }).collect();
        let file = crate::io::add_source(
            &mut s,
            "Crossfade source",
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![pcm] },
            None,
            FileFormat::Wav,
        );
        let mut first = Clip::audio(s.new_clip_id(), "Outgoing", file, 0, 0, 768);
        let mut second = Clip::audio(s.new_clip_id(), "Incoming", file, 900, 512, 768);
        first.fade_out = Fade { len: 256, shape: FadeShape::EqualPower, curvature: -0.3 };
        second.fade_in = Fade { len: 256, shape: FadeShape::SCurve, curvature: 0.25 };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips = vec![first, second];
        let mut e = Engine::new(s);
        let before = e.session_arc();
        let range = Range::new(0, 1_280);
        let original = soundcraft_mix::render_clips(e.session(), track, range);
        let args = json!({"tracks": [track.0], "at": 640, "preserve_fades": true});
        assert_eq!(e.execute("edit.separate", &args).unwrap()["separated"], 2);
        let pieces = e.session().track(track).unwrap().clips();
        assert_eq!(pieces.len(), 4);
        assert!(pieces.iter().all(|p| p.source() == Some(file)));
        let tail_offsets: std::collections::BTreeSet<_> = pieces.iter().filter(|p| p.start == 640).map(Clip::source_offset).collect();
        assert_eq!(tail_offsets, [640, 1_028].into_iter().collect());

        let separated = soundcraft_mix::render_clips(e.session(), track, range);
        assert!(separated[0].iter().zip(&original[0]).all(|(actual, expected)| (actual - expected).abs() < 3e-5));
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());
        assert!(!e.undo());
    }

    #[test]
    fn trim_to_file_boundaries_keeps_an_existing_crossfade() {
        let (mut e, t, ids) = trim_session(&[(0, 10_000, 0), (10_000, 10_000, 10_000)]);
        e.execute("edit.fades_create", &json!({"tracks": [t], "start": 9_500, "end": 10_500})).unwrap();
        let faded = bounds(&e, t);
        assert_eq!((faded[0].1, faded[1].0), (10_500, 9_500), "the fixture needs an overlapping crossfade");
        e.execute("edit.trim_to_file_boundaries", &json!({"clips": [ids[1].0]})).unwrap();
        assert_eq!(bounds(&e, t), vec![faded[0], (9_500, 60_000, 9_500)]);
    }

    #[test]
    fn restore_last_selection_swaps_back_to_the_previous_range_and_tracks() {
        let mut e = Engine::default();
        assert!(e.execute("edit.restore_last_selection", &json!({})).is_err(), "nothing to restore yet");
        let ids = e.execute("track.new", &json!({"count": 2})).unwrap()["tracks"].clone();
        e.execute("edit.select", &json!({"tracks": [ids[0]], "start": 1_000, "end": 4_000})).unwrap();
        e.execute("edit.select", &json!({"tracks": [ids[1]], "start": 7_000, "end": 9_000})).unwrap();
        let tracks = |e: &Engine| e.session().edit.selected_tracks.iter().map(|t| t.0).collect::<Vec<_>>();
        e.execute("edit.restore_last_selection", &json!({})).unwrap();
        assert_eq!(e.session().edit.selection, soundcraft_time::Range::new(1_000, 4_000));
        assert_eq!(json!(tracks(&e)), json!([ids[0]]));
        e.execute("edit.restore_last_selection", &json!({})).unwrap();
        assert_eq!(e.session().edit.selection, soundcraft_time::Range::new(7_000, 9_000));
        assert_eq!(json!(tracks(&e)), json!([ids[1]]));
    }

    #[test]
    fn a_sample_repair_changes_only_its_frame_and_undo_restores_the_source() {
        use craft_audio::AudioBuffer;
        use soundcraft_model::{ChannelFormat, SourceAudio, SourceId, TrackKind};
        use std::sync::Arc;

        let mut e = Engine::default();
        let track = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Take"));
        let source = SourceId(900);
        e.session_mut()
            .pool
            .insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0, 0.0, 1.0, 0.0, 0.0]] })));
        let clip = Clip::audio(e.session_mut().new_clip_id(), "Take", source, 0, 0, 5);
        let id = clip.id;
        e.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        e.execute("clip.repair_sample", &json!({"clip": id.0, "sample": 2})).unwrap();
        assert_eq!(soundcraft_model::clip_repair::value(&e.session().edit, id, 0, 2), Some(0.0), "the spike takes its neighbours' average");
        assert_eq!(e.session().pool.get(source).unwrap().buffer.channels[0], vec![0.0, 0.0, 1.0, 0.0, 0.0], "the source audio is untouched");
        assert!(e.undo());
        assert_eq!(soundcraft_model::clip_repair::value(&e.session().edit, id, 0, 2), None, "one undo restores the spike");
        e.execute("clip.repair_sample", &json!({"clip": id.0, "sample": 2, "value": 0.5})).unwrap();
        assert_eq!(soundcraft_model::clip_repair::value(&e.session().edit, id, 0, 2), Some(0.5));
        e.execute("clip.clear_sample_repairs", &json!({"clip": id.0})).unwrap();
        assert!(soundcraft_model::clip_repair::repairs(&e.session().edit, id).is_empty());
    }
}
fn repair_sample(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "clip.repair_sample";
    let ids = clip_ids_param(e, p);
    let first = ids.first().map(|id| id.0);
    if ids.is_empty() {
        return Err(bad(CMD, "select an audio clip to repair"));
    }
    let sample = p.get("sample").and_then(Value::as_i64).ok_or_else(|| bad(CMD, "`sample` must name a source frame"))?;
    let requested = p
        .get("value")
        .map(|value| {
            value.as_f64().filter(|value| value.is_finite()).map(|value| value as f32).ok_or_else(|| bad(CMD, "`value` must be a finite sample"))
        })
        .transpose()?;
    let channel = p
        .get("channel")
        .map(|value| value.as_u64().and_then(|value| usize::try_from(value).ok()).ok_or_else(|| bad(CMD, "`channel` must be a whole source channel")))
        .transpose()?;
    let mut repaired = 0usize;
    for id in ids {
        let Some((_, clip)) = e.session().find_clip(id) else { continue };
        if !clip.is_audio() {
            return Err(bad(CMD, "sample repair needs an audio clip"));
        }
        let ClipContent::Audio { source, offset } = clip.content else { continue };
        let audio = e.session().pool.get(source).cloned().ok_or_else(|| bad(CMD, "the clip's audio is unavailable"))?;
        let channels = audio.buffer.channels.len();
        let channel_range: Vec<usize> = channel.map_or_else(|| (0..channels).collect(), |channel| vec![channel]);
        if channel_range.iter().any(|channel| *channel >= channels) {
            return Err(bad(CMD, "`channel` is outside the clip's source audio"));
        }
        if sample < offset || sample >= offset.saturating_add(clip.length) || sample < 0 {
            return Err(bad(CMD, "`sample` must lie inside the clip's source span"));
        }
        for channel in channel_range {
            let source_channel = &audio.buffer.channels[channel];
            let index = usize::try_from(sample).unwrap_or(usize::MAX);
            if index >= source_channel.len() {
                return Err(bad(CMD, "`sample` is outside the source audio"));
            }
            let value = requested.unwrap_or_else(|| {
                let previous = index.checked_sub(1).and_then(|index| source_channel.get(index)).copied().unwrap_or(0.0);
                let next = source_channel.get(index + 1).copied().unwrap_or(0.0);
                (previous + next) * 0.5
            });
            soundcraft_model::clip_repair::set(&mut e.session_mut().edit, id, soundcraft_model::clip_repair::Repair { channel, sample, value });
            repaired += 1;
        }
    }
    if repaired == 0 {
        return Err(bad(CMD, "select an audio clip to repair"));
    }
    Ok(json!({"clip": first, "repaired": repaired}))
}

fn clear_sample_repairs(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let mut removed = 0usize;
    for id in ids {
        let before = soundcraft_model::clip_repair::repairs(&e.session().edit, id).len();
        if before == 0 {
            continue;
        }
        soundcraft_model::clip_repair::clear(&mut e.session_mut().edit, id);
        removed += before;
    }
    Ok(json!({"removed": removed}))
}
