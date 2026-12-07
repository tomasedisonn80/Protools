//! Clip menu commands.
use super::{CommandSpec, always, bad, clip_ids_param, f64_or, has_range, has_selection, i64_or, position_param, str_param, track_param};
use soundcraft_model::{Clip, ClipContent, ClipId, Session, TrackId};
use soundcraft_time::Samples;

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};

pub(super) mod loop_fades;
pub(super) mod loop_resize;
pub(super) mod midi_render;
mod rename_batch;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "clip.render_midi",
            "Render MIDI Clip to Audio",
            [],
            None,
            "{clip: MIDI clip ID, track: destination audio track, at: position}",
            always,
            midi_render::render
        ),
        cmd!("clip.edit_lock", "Edit Lock/Unlock", ["Clip"], Some("Cmd+L"), "{clips?}", has_selection, |e, p| flag(
            e,
            p,
            |c| c.edit_locked,
            |c, v| c.edit_locked = v
        )),
        cmd!("clip.time_lock", "Time Lock/Unlock", ["Clip"], Some("Ctrl+Alt+L"), "{clips?}", has_selection, |e, p| flag(
            e,
            p,
            |c| c.time_locked,
            |c, v| c.time_locked = v
        )),
        cmd!("clip.send_to_back", "Send to Back", ["Clip"], Some("Alt+Shift+B"), "{clips?}", has_selection, |e, p| layer(e, p, false)),
        cmd!("clip.bring_to_front", "Bring to Front", ["Clip"], Some("Alt+Shift+F"), "{clips?}", has_selection, |e, p| layer(e, p, true)),
        cmd!("clip.rating", "Rating", ["Clip", "Rating"], Some("Cmd+Alt+0-5"), "{clips?, rating: 0..5}", has_selection, |e, p| {
            let ids = clip_ids_param(e, p);
            let r = i64_or(p, "rating", 0).clamp(0, 5) as u8;
            let s = e.session_mut();
            for id in &ids {
                if let Some(c) = s.find_clip_mut(*id) {
                    c.rating = r
                }
            }
            Ok(json!({"rating": r}))
        }),
        cmd!(
            "clip.group",
            "Group",
            ["Clip"],
            Some("Cmd+Alt+G"),
            "{clips?, tracks?, start?, end?} — group whole clips or the material and silence in an edit range",
            has_selection,
            super::clip_groups::make
        ),
        cmd!("clip.ungroup", "Ungroup", ["Clip"], Some("Cmd+Alt+U"), "{clips?}", has_selection, super::clip_groups::ungroup),
        cmd!("clip.trim_group", "Trim Clip Group", [], None, "{clip, edge: start|end, to: position}", always, super::clip_groups::trim::apply),
        cmd!("clip.ungroup_all", "Ungroup All", ["Clip"], None, "{}", always, super::clip_groups::ungroup_all),
        cmd!(
            "clip.loop",
            "Loop...",
            ["Clip"],
            Some("Cmd+Alt+L"),
            "{clips?, count?: n, length?: samples, fill?: bool, crossfade_ms?, crossfade_shape?}: count includes the original; length and fill end exactly at the requested boundary; crossfade_ms enables audio crossfades between iterations",
            has_selection,
            loop_clips
        ),
        cmd!(
            "clip.resize_loop",
            "Resize Clip Loop",
            [],
            None,
            "{clip, edge: start|end, to: position} — trim or extend a repeated loop from its outer edge",
            always,
            loop_resize::resize
        ),
        cmd!(
            "clip.set_loop_period",
            "Set Loop Period",
            [],
            None,
            "{clip, to: position} — end the first repetition here and refill the fixed outer loop span",
            always,
            loop_resize::set_period
        ),
        cmd!("clip.rename", "Rename...", ["Clip"], Some("Cmd+Alt+Shift+R"), "{clip?, name}", has_selection, rename),
        cmd!(
            "clip.rename_batch",
            "Batch Rename...",
            ["Clip"],
            None,
            "{clips?, prefix} or {clips?, find, replace} — rename existing audio clip labels only",
            has_selection,
            rename_batch::rename
        ),
        cmd!(
            "clip.group_gain",
            "Group Gain Envelope...",
            ["Clip", "Clip Gain"],
            None,
            "{clip?, points: [[sample offset from group start, dB], ...]}",
            super::clip_groups::gain::available,
            super::clip_groups::gain::set
        ),
        cmd!(
            "clip.clear_group_gain",
            "Clear Group Gain Envelope",
            ["Clip", "Clip Gain"],
            None,
            "{clip?}",
            super::clip_groups::gain::available,
            super::clip_groups::gain::clear
        ),
        cmd!("clip.gain", "Clip Gain", [], None, "{clips?, db | delta_db}", has_selection, gain),
        cmd!("clip.gain_nudge_up", "Nudge Clip Gain Up", [], Some("Ctrl+Shift+Up"), "{clips?, step_db?: positive dB}", has_selection, |e, p| {
            nudge_gain(e, p, 1.0, "clip.gain_nudge_up")
        }),
        cmd!(
            "clip.gain_nudge_down",
            "Nudge Clip Gain Down",
            [],
            Some("Ctrl+Shift+Down"),
            "{clips?, step_db?: positive dB}",
            has_selection,
            |e, p| nudge_gain(e, p, -1.0, "clip.gain_nudge_down")
        ),
        cmd!("clip.gain_render", "Render", ["Clip", "Clip Gain"], None, "{clips?}", has_selection, |e, p| {
            let ids = clip_ids_param(e, p);
            let mut n = 0;
            for id in ids {
                if crate::io::render_clip_gain(e, "clip.gain_render", id)? {
                    n += 1
                }
            }
            Ok(json!({"rendered": n}))
        }),
        cmd!(
            "clip.gain_bypass",
            "Bypass",
            ["Clip", "Clip Gain"],
            None,
            "{clips?, value?: bool} — bypass or restore saved gain, or toggle when omitted",
            has_selection,
            gain_bypass
        ),
        cmd!("clip.identify_sync_point", "Identify Sync Point", ["Clip"], Some("Cmd+,"), "{clip?, at?}", has_selection, |e, p| {
            let at = position_param(e, "clip.identify_sync_point", p, "at")?.unwrap_or(e.session().edit.selection.start);
            let ids = clip_ids_param(e, p);
            let s = e.session_mut();
            for id in &ids {
                if let Some(c) = s.find_clip_mut(*id) {
                    c.sync_point = (at - c.start).clamp(0, c.length)
                }
            }
            Ok(json!({}))
        }),
        cmd!("clip.remove_sync_point", "Remove Sync Point", ["Clip"], None, "{clips?}", has_sync_point, remove_sync_point),
        cmd!(
            "clip.link_midi",
            "Link MIDI Clips",
            ["Clip"],
            None,
            "{clips?, linked?: bool} — link matching MIDI copies, or separate them with linked: false. An edit with Mirrored MIDI Editing off separates that copy",
            has_selection,
            crate::midi_mirror::link
        ),
        cmd!("clip.quantize_to_grid", "Quantize to Grid", ["Clip"], Some("Cmd+0"), "{clips?}", has_selection, quantize_to_grid),
        cmd!("clip.color", "Clip Color", [], None, "{clips?, color: [r,g,b] | null}", has_selection, |e, p| {
            let ids = clip_ids_param(e, p);
            let col = p.get("color").and_then(Value::as_array).map(|a| {
                let g = |i: usize| a.get(i).and_then(Value::as_u64).unwrap_or(0).min(255) as u8;
                [g(0), g(1), g(2)]
            });
            let s = e.session_mut();
            for id in &ids {
                if let Some(c) = s.find_clip_mut(*id) {
                    c.color = col
                }
            }
            Ok(json!({}))
        }),
        cmd!(
            "clip.elastic_properties",
            "Elastic Properties",
            ["Clip"],
            Some("Alt+5"),
            "{clips?, ratio?: 1.0, input_db?: -60..0} — set input attenuation, apply a pitch-preserving stretch on Elastic tracks, or apply varispeed elsewhere",
            has_selection,
            elastic
        ),
        cmd!("clip.analyze_elastic_events", "Analyze Elastic Events", ["Clip"], None, "{clip?}", has_selection, super::clip_analysis::analyze),
        cmd!(
            "clip.reset_elastic_analysis",
            "Reset Elastic Analysis",
            ["Clip"],
            None,
            "{clip?} — discard manual markers and confidence filtering, then redetect at source defaults",
            has_selection,
            super::clip_analysis::reset
        ),
        cmd!(
            "clip.edit_elastic_event",
            "Edit Elastic Event",
            [],
            None,
            "{clip?, source?: source sample to remove, at?: timeline position to add}",
            always,
            super::clip_analysis::edit
        ),
        cmd!(
            "clip.elastic_event_confidence",
            "Set Elastic Event Confidence",
            [],
            None,
            "{clip?, threshold: 0..1}",
            always,
            super::clip_analysis::threshold
        ),
        cmd!(
            query "clip.elastic_events", "Read Elastic Events", [], None, "{clip?}", always,
            super::clip_analysis::query
        ),
        cmd!(
            query "clip.source_tempo", "Estimate Source Tempo", [], None,
            "{clip?} — estimate quarter-note BPM and group source pulses using the declared source meter",
            always, super::clip_tempo::run
        ),
        cmd!(
            "clip.set_source_tempo",
            "Set Clip Source Tempo",
            [],
            None,
            "{clip?, bpm?: number|null} — read or declare the original tempo without changing playback",
            has_selection,
            super::clip_tempo::declare
        ),
        cmd!(
            "clip.set_source_meter",
            "Set Clip Source Meter",
            [],
            None,
            "{clip?, meter?: {numerator, denominator}|null} — original bar grouping without changing project meter",
            has_selection,
            super::clip_tempo::declare_meter
        ),
        cmd!(
            query "clip.warp_map", "Read Warp Anchors", [], None,
            "{clip?} — original source length, current range and source/target positions of stored anchors",
            always, super::clip_warp::query
        ),
        cmd!(
            "clip.warp_anchors",
            "Set Warp Anchors",
            [],
            None,
            "{clip?, anchors: [source sample offsets within the clip]}",
            has_selection,
            super::clip_warp::set_anchors
        ),
        cmd!(
            query "clip.warp_exterior_preview", "Check Exterior Stretch", [], None,
            "{clip?, source: sample offset within original clip, target: timeline position} — preview per-segment ratios and processor limits",
            always, super::clip_warp::preview
        ),
        cmd!(
            "clip.promote_elastic_event",
            "Promote Analysis Event to Warp Anchor",
            [],
            None,
            "{clip?, source: absolute sample address in the original audio}",
            has_selection,
            super::clip_warp::analysis::promote
        ),
        cmd!(
            "clip.follow_session_tempo",
            "Follow Session Tempo",
            [],
            None,
            "{clip?, enabled: true|false}",
            has_selection,
            super::clip_warp::tempo::set
        ),
        cmd!(
            "clip.warp_selection",
            "Warp Within Selection",
            [],
            None,
            "{clip?, source: original clip-relative event sample, target: position inside the time selection}",
            has_selection,
            super::clip_warp::interior::range
        ),
        cmd!(
            "clip.warp_interior",
            "Move Warp Anchor",
            [],
            None,
            "{clip?, source: original clip-relative sample offset, target: timeline position}",
            has_selection,
            super::clip_warp::interior::apply
        ),
        cmd!(
            "clip.warp_exterior",
            "Move Exterior Transient",
            [],
            None,
            "{clip?, source: sample offset within original clip, target: timeline position, input_db?: -60..0} — moves matching clips on active Edit group members by the same offset",
            has_selection,
            super::clip_warp::move_exterior
        ),
        cmd!(
            "clip.reset_warp",
            "Reset Warp Timing",
            [],
            None,
            "{clip?} — restore the original source timing and retain the Warp anchors",
            has_selection,
            super::clip_warp::reset
        ),
        cmd!("clip.remove_warp", "Remove Warp", ["Clip"], None, "{clips?}", has_selection, remove_warp),
        cmd!(
            "clip.place_source",
            "Place Audio File",
            [],
            None,
            "{source: id, track?: id|name (default: a new track), at?: position}",
            always,
            |e, p| {
                let src = p
                    .get("source")
                    .and_then(Value::as_u64)
                    .map(soundcraft_model::SourceId)
                    .ok_or_else(|| bad("clip.place_source", "`source` id required"))?;
                let at = position_param(e, "clip.place_source", p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
                let track = track_param(e, "clip.place_source", p, "track")?;
                let (name, frames, chans) = e
                    .session()
                    .source(src)
                    .map(|x| (x.name.clone(), i64::try_from(x.frames).unwrap_or(0), usize::from(x.channels)))
                    .ok_or_else(|| bad("clip.place_source", "no such audio file"))?;
                let s = e.session_mut();
                let t = match track {
                    Some(t) if s.track(t).is_some_and(|x| x.kind == soundcraft_model::TrackKind::Audio) => t,
                    Some(_) => return Err(bad("clip.place_source", "audio files go on audio tracks")),
                    None => {
                        let t =
                            s.add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::for_channels(chans.min(2)), Some(&name));
                        crate::no_input::assign_first_input(s, t)
                    }
                };
                let (sh, len) = (s.edit.edit_mode == soundcraft_model::EditMode::Shuffle, frames.max(1));
                let at = if sh { crate::edit::shuffle_slot(s, t, at, &[]) } else { at };
                if sh {
                    crate::edit::make_room(s, t, at, len).map_err(|why| bad("clip.place_source", why))?;
                }
                let id = s.new_clip_id();
                crate::edit::place_clip(s, t, soundcraft_model::Clip::audio(id, name, src, 0, at, len));
                Ok(json!({"clip": id, "track": t}))
            }
        ),
        cmd!(
            "clip.capture",
            "Capture...",
            ["Clip"],
            Some("Cmd+R"),
            "{name?, clip?, clips?, start?, end?}",
            has_range,
            crate::captured_clips::capture
        ),
        cmd!(
            "clip.place_reusable_group",
            "Place Reusable Clip Group",
            [],
            None,
            "{group: id, track?: first target track, at?}",
            always,
            crate::clip_group_file::place_reusable
        ),
        cmd!("clip.remove_reusable_group", "Remove Reusable Clip Group", [], None, "{group: id}", always, crate::clip_group_file::remove_reusable),
        cmd!("clip.place_captured", "Place Captured Clip", [], None, "{capture: id, track?, at?}", always, crate::captured_clips::place),
    ]
}

/// Warp clips. On Elastic tracks the material is rendered with a pitch-preserving time stretch
/// (the original source is remembered in `edit.values` so Remove Warp restores it).
fn elastic(e: &mut Engine, p: &Value) -> Result<Value> {
    use super::clip_stretch_input as input;

    const COMMAND: &str = "clip.elastic_properties";
    let ids = clip_ids_param(e, p);
    let requested_ratio = f64_or(p, "ratio", 1.0).clamp(0.05, 20.0);
    let input_db = input::param(p, COMMAND)?;
    let input_only = input_db.is_some() && p.get("ratio").is_none();
    let mut ratio = requested_ratio;
    let mut rendered = 0;
    for id in ids {
        let s = e.session();
        let Some((track, clip)) = s.find_clip(id).map(|(track, clip)| (track, clip.clone())) else { continue };
        let exterior = super::clip_warp::has_rendered_warp(s, id);
        let timing_edited = crate::edit::clip_needs_elastic_resolution(s, &clip);
        if exterior && !input_only {
            return Err(bad(COMMAND, "reset Warp timing before applying a uniform stretch"));
        }
        if input_db.is_some() && (clip.edit_locked || clip.time_locked) {
            return Err(bad(COMMAND, format!("unlock `{}` to change its Elastic input", clip.name)));
        }
        if input_only {
            ratio = elastic_ratio(s, id).unwrap_or(1.0);
        }
        let changed_input = input_db.filter(|db| *db != input::elastic_input_db(s, id));
        let apply_stretch = !input_only || (!exterior && timing_edited && changed_input.is_some());
        if apply_stretch || changed_input.is_some() {
            let s = e.session_mut();
            if let Some(db) = changed_input {
                input::store(s, id, db);
            }
            if apply_stretch {
                rendered += usize::from(apply_elastic(s, track, clip, ratio, COMMAND)?);
            }
        }
    }
    Ok(json!({"ratio": ratio, "rendered": rendered}))
}

fn apply_elastic(s: &mut Session, track: TrackId, clip: Clip, ratio: f64, command: &str) -> Result<bool> {
    use super::clip_stretch_input as input;

    let id = clip.id;
    super::clip_warp::forget(s, id);
    if pitch_preserving_elastic(s, track) && clip.is_audio() {
        let base = unwarped_clip(s, clip);
        return render_elastic(s, track, base, ratio, command);
    }
    if clip.is_audio() && (input::elastic_input_db(s, id) != 0.0 || input::is_attenuated_varispeed(s, id)) {
        return input::render_varispeed(s, track, clip, ratio, command);
    }
    if let Some(clip) = s.find_clip_mut(id) {
        clip.stretch = ratio;
    }
    Ok(false)
}

pub(super) fn pitch_preserving_elastic(s: &Session, track: TrackId) -> bool {
    s.track(track).and_then(|track| track.elastic.as_deref()).is_some_and(|mode| mode != "varispeed")
}

pub(super) fn unwarped_clip(s: &Session, mut clip: Clip) -> Clip {
    if let Some((source, offset, length)) = warp_original(s, clip.id) {
        clip.content = ClipContent::Audio { source, offset };
        clip.length = length.max(1);
        clip.stretch = 1.0;
    }
    clip
}

pub(super) fn render_elastic(s: &mut Session, track: TrackId, base: Clip, ratio: f64, command: &str) -> Result<bool> {
    let id = base.id;
    if super::clip_warp::has_rendered_warp(s, id) {
        return Err(bad(command, "reset Warp timing before applying a uniform stretch"));
    }
    super::clip_warp::forget(s, id);
    let out_len = soundcraft_time::to_samples(base.length as f64 * ratio).max(1);
    let Some(clip) = prepare_elastic_clip(s, track, base, out_len, ratio, command)? else { return Ok(false) };
    let rendered = soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, &clip).is_none();
    super::more_util::replace_clip(s, track, id, clip);
    Ok(rendered)
}

/// Render a warp before inserting or replacing its clip, retaining the original media for Remove Warp.
pub(crate) fn prepare_elastic_clip(
    s: &mut Session,
    track: TrackId,
    mut base: Clip,
    out_len: Samples,
    ratio: f64,
    command: &str,
) -> Result<Option<Clip>> {
    let id = base.id;
    if soundcraft_model::elastic_playback::realtime(s, track) && base.is_audio() {
        super::clip_warp::live::prepare_uniform(s, &mut base, out_len, command)?;
        return Ok(Some(base));
    }
    let input_gain = super::clip_stretch_input::gain(s, id);
    let Some(source) = super::more_util::render_stretched_on_track(s, track, command, &base, out_len, input_gain)? else { return Ok(None) };
    if let ClipContent::Audio { source, offset } = base.content {
        remember_warp_original(s, id, source, offset, base.length);
    }
    s.edit.values.remove(&crate::edit::elastic_key(id, "input_varispeed"));
    s.edit.values.insert(crate::edit::elastic_key(id, "ratio"), ratio);
    base.content = ClipContent::Audio { source, offset: 0 };
    base.length = out_len;
    base.stretch = 1.0;
    base.clamp_fades();
    Ok(Some(base))
}

pub(super) fn remember_warp_original(s: &mut Session, id: ClipId, source: soundcraft_model::SourceId, offset: Samples, len: Samples) {
    if legacy_warp_original(s, id).is_none() {
        let key = |field| crate::edit::elastic_key(id, field);
        s.edit.values.insert(key("src"), source.0 as f64);
        s.edit.values.insert(key("off"), offset as f64);
        s.edit.values.insert(key("len"), len as f64);
    }
}

pub(super) fn forget_rendered_warp(s: &mut Session, clip: ClipId) {
    super::clip_warp::forget(s, clip);
    clear_legacy_warp(s, clip);
}

pub(super) fn clear_legacy_warp(s: &mut Session, clip: ClipId) {
    for field in ["src", "off", "len", "ratio", "input_varispeed"] {
        s.edit.values.remove(&crate::edit::elastic_key(clip, field));
    }
}

fn remove_warp(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let mut n = 0;
    for id in &ids {
        if let Some((track, clip)) = s.find_clip(*id)
            && let Some(restored) = super::clip_warp::restored(s, clip, "clip.remove_warp")?
        {
            super::clip_warp::ensure_space(s, track, clip, restored.range(), "clip.remove_warp")?;
            super::clip_warp::replace(s, track, restored);
            forget_rendered_warp(s, *id);
            n += 1;
            continue;
        }
        let orig = legacy_warp_original(s, *id);
        if let Some(c) = s.find_clip_mut(*id) {
            c.stretch = 1.0;
            if let Some((src, off, len)) = orig {
                c.content = soundcraft_model::ClipContent::Audio { source: src, offset: off };
                c.length = len.max(1);
                c.clamp_fades();
                n += 1;
            }
        }
        forget_rendered_warp(s, *id);
    }
    Ok(json!({"restored": n}))
}

/// The last authored Elastic ratio, including clips whose stretch is baked into a rendered source.
pub fn elastic_ratio(s: &soundcraft_model::Session, id: ClipId) -> Option<f64> {
    let (_, clip) = s.find_clip(id)?;
    let value = s.edit.value(&crate::edit::elastic_key(id, "ratio"), clip.stretch);
    Some(if value.is_finite() { value.clamp(0.05, 20.0) } else { 1.0 })
}

/// The audio a warped clip was rendered from, while that file is still in the session.
pub(crate) fn warp_original(s: &soundcraft_model::Session, id: ClipId) -> Option<(soundcraft_model::SourceId, Samples, Samples)> {
    super::clip_warp::original(s, id).or_else(|| legacy_warp_original(s, id))
}

pub(super) fn legacy_warp_original(s: &Session, id: ClipId) -> Option<(soundcraft_model::SourceId, Samples, Samples)> {
    let v = |k: &str| s.edit.values.get(&crate::edit::elastic_key(id, k)).copied();
    let src = soundcraft_model::SourceId(v("src")? as u64);
    s.source(src)?;
    Some((src, v("off")? as i64, v("len")? as i64))
}

fn flag(e: &mut Engine, p: &Value, get: fn(&soundcraft_model::Clip) -> bool, set: fn(&mut soundcraft_model::Clip, bool)) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let v = p.get("value").and_then(Value::as_bool).unwrap_or_else(|| !ids.iter().all(|id| s.find_clip(*id).is_some_and(|(_, c)| get(c))));
    for id in &ids {
        if let Some(c) = s.find_clip_mut(*id) {
            set(c, v);
        }
    }
    Ok(json!({"value": v, "clips": ids.len()}))
}

fn layer(e: &mut Engine, p: &Value, front: bool) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    for t in &mut s.tracks {
        if let Some(pl) = t.playlist_mut() {
            let (mut sel, mut rest): (Vec<_>, Vec<_>) = pl.clips.drain(..).partition(|c| ids.contains(&c.id));
            if front {
                rest.append(&mut sel);
                pl.clips = rest;
            } else {
                sel.append(&mut rest);
                pl.clips = sel;
            }
        }
    }
    Ok(json!({}))
}

/// The most loops `clip.loop` makes of one clip.
const MAX_LOOPS: i64 = 1000;

fn loop_clips(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let count = i64_or(p, "count", 4).clamp(1, MAX_LOOPS);
    let total = position_param(e, "clip.loop", p, "length")?;
    let fill = p.get("fill").and_then(Value::as_bool).unwrap_or(false);
    let fade = loop_fades::Settings::parse(e.session(), p)?;
    let s = e.session_mut();
    let session_end = s.content_end();
    let mut made = 0;
    for id in ids {
        let Some((tid, mut c)) = s.find_clip(id).map(|(t, c)| (t, c.clone())) else { continue };
        if c.length <= 0 {
            continue;
        }
        let len = c.length;
        // Where the looped clip ends: the next clip or the session end, or `length` after the start.
        let end = if fill {
            let next = s.track(tid).and_then(|t| t.clips().iter().filter(|x| x.id != c.id && x.start >= c.end()).map(|x| x.start).min());
            Some(next.unwrap_or(session_end))
        } else {
            total.map(|l| c.start.saturating_add(l))
        };
        // Whole iterations, then one cut short to reach `end` exactly.
        let (reps, last) = match end {
            Some(end) => {
                let span = end.saturating_sub(c.end()).max(0);
                let (whole, rest) = (span / len, span % len);
                let reps = whole.saturating_add(i64::from(rest > 0));
                if reps > MAX_LOOPS {
                    return Err(bad(
                        "clip.loop",
                        format!("“{}” would need {reps} loops to fill that; a clip loops at most {MAX_LOOPS} times", c.name),
                    ));
                }
                (reps, if rest > 0 { rest } else { len })
            }
            None => ((count - 1).clamp(0, MAX_LOOPS), len),
        };
        if reps == 0 {
            continue;
        }
        if c.loop_id.is_none() {
            let lid = s.alloc();
            if let Some(src) = s.find_clip_mut(id) {
                src.loop_id = Some(lid);
            }
            c.loop_id = Some(lid);
            loop_resize::remember(s, &c, fade)?;
        }
        let faded = fade.map(|fade| fade.sources(s, &c, reps, last)).transpose()?.unwrap_or_default();
        let mut copies = Vec::new();
        for k in 1..=reps {
            let mut nc = c.clone();
            nc.start = 0;
            if k == reps && last < c.length {
                // `start` is 0 here, so the end is the length; the trim also shortens the fades to fit and removes a sync point past the cut.
                nc.trim_end_to(last);
            }
            faded.apply(&mut nc, k == reps);
            copies.push((c.start + c.length * k, nc));
        }
        for (at, nc) in copies {
            let length = nc.length;
            let _ = crate::edit::paste(s, tid, at, &[nc], length, false);
            made += 1;
        }
    }
    Ok(json!({"loops": made}))
}

fn rename(e: &mut Engine, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad("clip.rename", "`name` required"))?.to_string();
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    for id in &ids {
        if let Some(c) = s.find_clip_mut(*id) {
            c.name = name.clone();
        }
    }
    Ok(json!({"clips": ids.len()}))
}

fn gain_bypass(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::clip_gain;

    let value = p.get("value").map(|v| v.as_bool().ok_or_else(|| bad("clip.gain_bypass", "`value` must be a boolean"))).transpose()?;
    let session = e.session();
    let ids: Vec<_> = clip_ids_param(e, p).into_iter().filter(|&id| session.find_clip(id).is_some_and(|(_, clip)| clip.is_audio())).collect();
    if ids.is_empty() {
        return Err(bad("clip.gain_bypass", "select an audio clip"));
    }
    let value = value.unwrap_or_else(|| !ids.iter().all(|&id| clip_gain::bypassed(&session.edit, id)));
    for &id in &ids {
        if clip_gain::bypassed(&e.session().edit, id) != value {
            clip_gain::set_bypassed(&mut e.session_mut().edit, id, value);
        }
    }
    Ok(json!({"bypass": value, "clips": ids.len()}))
}

fn gain(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let abs = p.get("db").and_then(Value::as_f64);
    let delta = p.get("delta_db").and_then(Value::as_f64);
    if abs.is_none() && delta.is_none() {
        return Err(bad("clip.gain", "`db` or `delta_db` required"));
    }
    let s = e.session_mut();
    for id in &ids {
        if let Some(c) = s.find_clip_mut(*id) {
            let v = abs.unwrap_or(f64::from(c.gain_db) + delta.unwrap_or(0.0));
            c.gain_db = if v.is_finite() { (v as f32).clamp(-144.0, 36.0) } else { c.gain_db };
        }
    }
    Ok(json!({"clips": ids.len()}))
}

fn nudge_gain(e: &mut Engine, p: &Value, direction: f64, command: &str) -> Result<Value> {
    let step = p
        .get("step_db")
        .map_or(Some(1.0), Value::as_f64)
        .filter(|step| step.is_finite() && *step > 0.0)
        .ok_or_else(|| bad(command, "`step_db` must be positive and finite"))?;
    let clips = clip_ids_param(e, p);
    gain(e, &json!({"clips": clips, "delta_db": direction * step}))
}

/// Sync point 0 is "none" (edit_window only draws one when > 0).
fn has_sync_point(e: &Engine) -> std::result::Result<(), String> {
    let s = e.session();
    if clip_ids_param(e, &json!({})).iter().any(|id| s.find_clip(*id).is_some_and(|(_, c)| c.sync_point != 0)) {
        Ok(())
    } else {
        Err("no selected clip has a sync point".into())
    }
}

fn remove_sync_point(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session();
    // Only clips that have a point are touched, so a call that changes nothing leaves no undo step.
    let ids: Vec<ClipId> = clip_ids_param(e, p).into_iter().filter(|id| s.find_clip(*id).is_some_and(|(_, c)| c.sync_point != 0)).collect();
    if !ids.is_empty() {
        let s = e.session_mut();
        for id in &ids {
            if let Some(c) = s.find_clip_mut(*id) {
                c.sync_point = 0
            }
        }
    }
    Ok(json!({"clips": ids.len()}))
}

fn quantize_to_grid(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session();
    let moves: Vec<(soundcraft_model::ClipId, i64)> =
        ids.iter().filter_map(|id| s.find_clip(*id).map(|(_, c)| (*id, crate::edit::grid_delta(s, c, 0, false, &ids)))).collect();
    let s = e.session_mut();
    for (id, d) in &moves {
        crate::edit::move_clips(s, &[*id], *d, &[]);
    }
    Ok(json!({"clips": moves.len()}))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use soundcraft_model::{ClipId, TrackId};

    #[test]
    fn gain_bypass_keeps_saved_gain_and_fades_through_reopen_and_split() {
        use soundcraft_model::{ChannelFormat, Clip, Fade, FadeShape, FileFormat, Session, TrackKind, clip_gain};

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Bypass fixture"));
        let source = crate::io::add_source(
            &mut session,
            "Generated constant signal",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 256]] },
            None,
            FileFormat::Wav,
        );
        let id = session.new_clip_id();
        let mut clip = Clip::audio(id, "Gain edits", source, 0, 0, 256);
        clip.gain_db = -6.0;
        clip.gain_env = vec![(0, 0.0), (96, 12.0), (255, 2.0)];
        clip.fade_in = Fade { len: 32, shape: FadeShape::Linear, ..Default::default() };
        crate::edit::place_clip(&mut session, track, clip.clone());
        let mut engine = crate::Engine::new(session);
        let render = |engine: &crate::Engine| soundcraft_mix::render_clips(engine.session(), track, clip.range()).remove(0);
        let original = render(&engine);
        assert!((original[96] - 0.25).abs() > 0.1);

        assert_eq!(engine.execute("clip.gain_bypass", &json!({ "clip": id.0 })).unwrap()["bypass"], true);
        let bypassed = render(&engine);
        assert_eq!(bypassed[0], 0.0);
        assert!((bypassed[16] - 0.125).abs() < 1e-6);
        assert!(bypassed[32..].iter().all(|&sample| sample == 0.25));
        assert_eq!(engine.session().find_clip(id).unwrap().1, &clip);
        assert!(engine.execute("clip.gain_render", &json!({ "clip": id.0 })).is_err());
        assert_eq!(engine.session().find_clip(id).unwrap().1, &clip);
        engine.execute("setup.reset_edit_state", &json!({})).unwrap();
        assert_eq!(render(&engine), bypassed);

        let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
        crate::io::open_session_bytes(&mut engine, "Audition.scraftz", &bytes).unwrap();
        assert_eq!(render(&engine), bypassed);
        assert_eq!(engine.execute("clip.gain_bypass", &json!({ "clip": id.0, "value": false })).unwrap()["bypass"], false);
        assert_eq!(render(&engine), original);
        engine.execute("clip.gain_bypass", &json!({ "clip": id.0, "value": true })).unwrap();
        crate::edit::separate_at(engine.session_mut(), track, 64);
        crate::edit::separate_at_points(engine.session_mut(), track, &[128, 192]);
        let session = engine.session();
        let pieces = session.track(track).unwrap().clips();
        assert_eq!(pieces.len(), 4);
        assert!(pieces.iter().all(|piece| clip_gain::bypassed(&session.edit, piece.id)));
        assert_eq!(render(&engine), bypassed);
    }

    #[test]
    fn elastic_warp_renders_and_remove_warp_restores() {
        let mut e = crate::demo::demo_engine();
        let pad = e.session().track_by_name("Pad").map(|t| t.id.0).unwrap();
        e.execute("track.elastic", &json!({"track": pad, "algorithm": "polyphonic"})).unwrap();
        let cid = e.session().track(TrackId(pad)).unwrap().clips()[0].id.0;
        let s = e.session();
        let original = s.find_clip(ClipId(cid)).unwrap().1;
        let len0 = original.length;
        assert!(!crate::edit::clip_has_elastic_processing(s, original));
        let r = e.execute("clip.elastic_properties", &json!({"clips": [cid], "ratio": 1.5})).unwrap();
        assert_eq!(r["rendered"], 1);
        let c = e.session().find_clip(ClipId(cid)).unwrap().1.clone();
        assert!((c.length as f64 - len0 as f64 * 1.5).abs() < 2.0, "{} vs {}", c.length, len0);
        assert_eq!(c.stretch, 1.0);
        assert!(crate::edit::clip_has_elastic_processing(e.session(), &c));
        // Re-warping starts from the original, not the rendered audio.
        e.execute("clip.elastic_properties", &json!({"clips": [cid], "ratio": 0.5})).unwrap();
        let c = e.session().find_clip(ClipId(cid)).unwrap().1.clone();
        assert!((c.length as f64 - len0 as f64 * 0.5).abs() < 2.0);
        e.execute("clip.remove_warp", &json!({"clips": [cid]})).unwrap();
        let s = e.session();
        let restored = s.find_clip(ClipId(cid)).unwrap().1;
        assert_eq!(restored.length, len0);
        assert!(!crate::edit::clip_has_elastic_processing(s, restored));
    }

    /// A clip on an Elastic track playing `clip_len` samples of a source that is silent before `tone_at`.
    fn elastic_clip(source_len: usize, tone_at: usize, clip_len: i64) -> (crate::Engine, TrackId, ClipId) {
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Elastic"));
        let samples = (0..source_len).map(|i| if i >= tone_at { (i as f32 * 0.2).sin() * 0.4 } else { 0.0 }).collect();
        let buf = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
        let src = crate::io::add_source(&mut s, "Tone", buf, None, soundcraft_model::FileFormat::Wav);
        let cid = s.new_clip_id();
        crate::edit::place_clip(&mut s, t, Clip::audio(cid, "Clip", src, 0, 0, clip_len));
        let mut e = crate::Engine::new(s);
        e.execute("track.elastic", &json!({"track": t.0, "algorithm": "polyphonic"})).unwrap();
        (e, t, cid)
    }

    fn rendered_peak(e: &crate::Engine, t: TrackId, cid: ClipId) -> f32 {
        let range = e.session().find_clip(cid).unwrap().1.range();
        soundcraft_mix::render_clips(e.session(), t, range).iter().flatten().fold(0.0, |m, x| m.max(x.abs()))
    }

    /// Elastic Properties stretches the material the clip plays, by the requested ratio (#227).
    #[test]
    fn elastic_properties_stretches_the_clip_material() {
        let (mut e, t, cid) = elastic_clip(20_000, 10_000, 20_000);
        e.execute("clip.elastic_properties", &json!({"clips": [cid.0], "ratio": 2.0})).unwrap();
        assert_eq!(e.session().find_clip(cid).unwrap().1.length, 40_000);
        assert!(rendered_peak(&e, t, cid) > 0.3, "the tone in the second half was lost");

        let (mut e, t, cid) = elastic_clip(60_000, 20_000, 20_000);
        e.execute("clip.elastic_properties", &json!({"clips": [cid.0], "ratio": 0.5})).unwrap();
        assert_eq!(rendered_peak(&e, t, cid), 0.0, "audio from past the clip end leaked in");

        for (ratio, len) in [(4.0, 80_000), (0.2, 4_000)] {
            let (mut e, _, cid) = elastic_clip(20_000, 10_000, 20_000);
            e.execute("clip.elastic_properties", &json!({"clips": [cid.0], "ratio": ratio})).unwrap();
            assert_eq!(e.session().find_clip(cid).unwrap().1.length, len, "ratio {ratio}");
        }
    }

    const DRUM_HITS: [usize; 3] = [4_800, 14_400, 25_200];
    const DRUM_FRAMES: usize = 36_000;

    fn dry_percussion(rate: u32) -> Vec<f32> {
        let phase = |frame: usize, hz: f32| std::f32::consts::TAU * frame as f32 * hz / rate as f32;
        let mut pcm: Vec<_> = (0..DRUM_FRAMES).map(|i| phase(i, 500.0).sin() * 0.035).collect();
        for hit in DRUM_HITS {
            pcm[hit] += 0.9;
            for j in 1..=480 {
                pcm[hit + j] += phase(j, 1_800.0).cos() * (1.0 - j as f32 / 480.0) * 0.45;
            }
        }
        pcm
    }

    fn pitch_bin(samples: &[f32], rate: u32, hz: f32) -> f32 {
        let (real, imaginary) = samples.iter().enumerate().fold((0.0, 0.0), |(real, imaginary), (i, &sample)| {
            let (sin, cos) = (std::f32::consts::TAU * i as f32 * hz / rate as f32).sin_cos();
            (real + sample * cos, imaginary + sample * sin)
        });
        real.hypot(imaginary) / samples.len() as f32
    }

    #[test]
    fn rhythmic_audio_stretch_repositions_attacks_without_smearing_them_or_retuning_the_tail() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
        use soundcraft_time::Range;

        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Rhythmic fixture"));
        let dry = dry_percussion(rate);
        let dry_channels: Vec<_> = vec![dry.clone(), dry.iter().map(|sample| -0.5 * sample).collect()];
        let source_offset = 1_536;
        let fixture = dry_channels.iter().map(|c| [vec![0.99; source_offset], c.clone(), vec![0.99; 1_536]].concat()).collect::<Vec<_>>();
        let source = crate::io::add_source(
            &mut s,
            "Generated drum pattern",
            craft_audio::AudioBuffer { sample_rate: rate, channels: fixture.clone() },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Trimmed drum pattern", source, source_offset as i64, 6_000, DRUM_FRAMES as i64);
        crate::edit::place_clip(&mut s, track, clip.clone());
        let mut engine = crate::Engine::new(s);

        for (command, ratio) in [("clip.elastic_properties", 0.65), ("edit.tce_to_timeline", 1.5)] {
            let target = (clip.length as f64 * ratio).round() as i64;
            engine.execute("track.elastic", &json!({"track": track.0, "algorithm": "rhythmic"})).unwrap();
            let before = engine.session_arc();
            let history = engine.undo_history().len();
            let args = json!({"clip": clip.id.0, "ratio": ratio, "start": clip.start, "end": clip.start + target});
            engine.execute(command, &args).unwrap();
            let s = engine.session();
            let warped = s.find_clip(clip.id).unwrap().1;
            assert_eq!(warped.range(), Range::new(clip.start, clip.start + target));
            assert_eq!(warped.stretch, 1.0);
            assert_eq!(s.pool.get(source).unwrap().buffer.channels, fixture);
            let pcm = soundcraft_mix::render_clips(s, track, warped.range());
            assert_eq!(pcm[0].len(), target as usize);
            let peaks: Vec<_> = pcm[0].iter().enumerate().filter_map(|(i, &value)| (value > 0.75).then_some(i)).collect();
            assert_eq!(peaks.len(), DRUM_HITS.len(), "there must be one attack per hit");
            for (input, output) in DRUM_HITS.into_iter().zip(peaks) {
                let expected = (input as f64 * ratio).round() as usize;
                assert!(output.abs_diff(expected) <= 24, "expected attack at {expected}, found {output}");
                assert!(pcm[0][output..output + 120].iter().zip(&dry[input..input + 120]).all(|(a, b)| (a - b).abs() < 1e-6));
            }
            let between = (7_000.0 * ratio) as usize;
            let tail = &pcm[0][between..between + 1_600];
            let pitch = pitch_bin(tail, rate, 500.0);
            assert!(pitch > 0.01 && pitch > 8.0 * pitch_bin(tail, rate, (500.0 / ratio) as f32));
            assert!(pcm[0].iter().zip(&pcm[1]).all(|(left, right)| (left * -0.5 - right).abs() < 1e-6));
            assert_eq!(engine.undo_history().len(), history + 1);
            assert!(engine.undo());
            assert_eq!(engine.session(), before.as_ref());
        }

        engine.execute("track.elastic", &json!({"track": track.0, "algorithm": "polyphonic"})).unwrap();
        engine.execute("clip.elastic_properties", &json!({"clip": clip.id.0, "ratio": 1.5})).unwrap();
        let s = engine.session();
        let source = s.find_clip(clip.id).unwrap().1.source().unwrap();
        assert_eq!(s.pool.get(source).unwrap().buffer.channels, soundcraft_dsp::offline::time_stretch(&dry_channels, 1.5, rate as f32));
    }

    #[test]
    fn warping_and_unwarping_keep_fades_within_the_clip() {
        let (mut e, _, cid) = elastic_clip(20_000, 10_000, 20_000);
        if let Some(c) = e.session_mut().find_clip_mut(cid) {
            c.fade_in.len = 20_000;
            c.fade_out.len = 20_000;
        }
        e.execute("clip.elastic_properties", &json!({"clips": [cid.0], "ratio": 0.5})).unwrap();
        let c = e.session().find_clip(cid).unwrap().1.clone();
        assert!(c.fade_in.len <= c.length && c.fade_out.len <= c.length, "{} {} {}", c.length, c.fade_in.len, c.fade_out.len);

        let (mut e, _, cid) = elastic_clip(20_000, 10_000, 20_000);
        e.execute("clip.elastic_properties", &json!({"clips": [cid.0], "ratio": 2.0})).unwrap();
        if let Some(c) = e.session_mut().find_clip_mut(cid) {
            c.fade_in.len = 40_000;
        }
        e.execute("clip.remove_warp", &json!({"clips": [cid.0]})).unwrap();
        let c = e.session().find_clip(cid).unwrap().1.clone();
        assert!(c.fade_in.len <= c.length, "{} {}", c.length, c.fade_in.len);
    }

    #[test]
    fn remove_warp_keeps_the_audio_when_the_original_file_is_gone() {
        let mut e = crate::demo::demo_engine();
        let pad = e.session().track_by_name("Pad").map(|t| t.id).unwrap();
        e.execute("track.elastic", &json!({"track": pad, "algorithm": "polyphonic"})).unwrap();
        let clip = e.session().track(pad).unwrap().clips()[0].clone();
        e.execute("clip.elastic_properties", &json!({"clips": [clip.id], "ratio": 1.5})).unwrap();
        e.execute("clip.clear", &json!({"sources": [clip.source()]})).unwrap();
        let r = e.execute("clip.remove_warp", &json!({"clips": [clip.id]})).unwrap();
        assert_eq!(r["restored"], 0);
        let src = e.session().find_clip(clip.id).and_then(|(_, c)| c.source()).unwrap();
        assert!(e.session().source(src).is_some());
    }

    #[test]
    fn gain_nudges_one_db_at_a_time_up_to_the_ceiling() {
        let mut e = crate::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").unwrap().clips()[0].id;
        let gain = |e: &crate::Engine| e.session().find_clip(kick).unwrap().1.gain_db;
        e.execute("edit.select", &json!({"clips": [kick.0]})).unwrap();
        e.execute("clip.gain_nudge_up", &json!({})).unwrap();
        e.execute("clip.gain_nudge_up", &json!({})).unwrap();
        e.execute("clip.gain_nudge_down", &json!({})).unwrap();
        assert_eq!(gain(&e), 1.0);
        e.execute("clip.gain", &json!({"db": 35.5})).unwrap();
        e.execute("clip.gain_nudge_up", &json!({})).unwrap();
        assert_eq!(gain(&e), 36.0);
    }

    /// Three 10 000-sample clips side by side on one track; sync points are set by each test.
    fn three_clips() -> (crate::Engine, [ClipId; 3]) {
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialog"));
        let buf = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.1; 10_000]] };
        let src = crate::io::add_source(&mut s, "Line", buf, None, soundcraft_model::FileFormat::Wav);
        let ids = [0, 1, 2].map(|k| {
            let cid = s.new_clip_id();
            crate::edit::place_clip(&mut s, t, Clip::audio(cid, "Line", src, 0, k * 12_000, 10_000));
            cid
        });
        (crate::Engine::new(s), ids)
    }

    fn sync_of(e: &crate::Engine, id: ClipId) -> i64 {
        e.session().find_clip(id).unwrap().1.sync_point
    }

    #[test]
    fn remove_sync_point_clears_the_point_identify_set() {
        let (mut e, [a, ..]) = three_clips();
        e.execute("edit.select", &json!({"clips": [a.0]})).unwrap();
        e.execute("clip.identify_sync_point", &json!({"at": 4_000})).unwrap();
        assert_eq!(sync_of(&e, a), 4_000);
        e.execute("clip.remove_sync_point", &json!({})).unwrap();
        assert_eq!(sync_of(&e, a), 0);
    }

    #[test]
    fn remove_sync_point_clears_every_selected_clip_and_only_those() {
        let (mut e, [a, b, c]) = three_clips();
        for (id, at) in [(a, 1_000), (b, 2_000), (c, 3_000)] {
            e.session_mut().find_clip_mut(id).unwrap().sync_point = at;
        }
        e.execute("edit.select", &json!({"clips": [a.0, b.0]})).unwrap();
        let r = e.execute("clip.remove_sync_point", &json!({})).unwrap();
        assert_eq!(r["clips"], 2);
        assert_eq!([sync_of(&e, a), sync_of(&e, b), sync_of(&e, c)], [0, 0, 3_000]);
    }

    #[test]
    fn remove_sync_point_is_disabled_unless_a_selected_clip_has_one() {
        let (mut e, [a, b, c]) = three_clips();
        e.session_mut().find_clip_mut(c).unwrap().sync_point = 3_000;
        let enabled = |e: &crate::Engine| crate::find_command("clip.remove_sync_point").unwrap().info(e).enabled;
        e.execute("edit.select", &json!({"clips": [a.0, b.0]})).unwrap();
        assert!(!enabled(&e), "neither selected clip has a sync point (the unselected one does)");
        e.execute("edit.select", &json!({"clips": [b.0, c.0]})).unwrap();
        assert!(enabled(&e));
    }

    #[test]
    fn remove_sync_point_is_one_undo_step_that_puts_the_points_back() {
        let (mut e, [a, b, _]) = three_clips();
        for (id, at) in [(a, 1_000), (b, 2_000)] {
            e.session_mut().find_clip_mut(id).unwrap().sync_point = at;
        }
        e.execute("edit.select", &json!({"clips": [a.0, b.0]})).unwrap();
        let steps = e.undo_history().len();
        e.execute("clip.remove_sync_point", &json!({})).unwrap();
        assert_eq!(e.undo_history().len(), steps + 1);
        assert_eq!(e.undo_label(), Some("Remove Sync Point"));
        assert_eq!([sync_of(&e, a), sync_of(&e, b)], [0, 0]);
        assert!(e.undo());
        assert_eq!([sync_of(&e, a), sync_of(&e, b)], [1_000, 2_000]);
    }
}
