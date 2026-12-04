//! More Edit menu commands: Cut/Copy/Clear Special variants, Paste Special, selection helpers,
//! Space Clips, Snap to, Copy/Move Selection to playlists, TCE, and automation coalesce/trim/glide.
use super::{
    CommandSpec, always, bad, bool_or, clip_ids_param, has_clipboard, has_range, has_selection, position_param, range_param, str_param,
    tracks_required,
};

use super::more_util::{clip_db, render_stretched_on_track, replace_clip, set_clip_env, target_playlist};
use crate::edit as ops;
use crate::{Clipboard, Engine, Result, TransportRequest, cmd};
use serde_json::{Value, json};
use soundcraft_model::{AutoParam, AutomationLane, Clip, ClipContent, ClipId, EditMode, Playlist, Session, TrackId};
use soundcraft_time::{Range, Samples};

#[derive(Clone, Copy, PartialEq)]
enum Lanes {
    All,
    Pan,
    Plugin,
}

impl Lanes {
    fn hit(self, p: &AutoParam) -> bool {
        match self {
            Lanes::All => true,
            Lanes::Pan => matches!(p, AutoParam::Pan(_)),
            Lanes::Plugin => matches!(p, AutoParam::Plugin { .. }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrimEdit {
    Trim,
    Glide,
    GlideAndHold,
}

#[derive(Clone, Copy, PartialEq)]
enum Dest {
    Target,
    New,
    Duplicate,
}

fn has_clip_gain_clipboard(e: &Engine) -> std::result::Result<(), String> {
    if e.clipboard.clip_gain.is_empty() { Err("no clip gain has been copied".into()) } else { Ok(()) }
}

fn has_clip_effects_clipboard(e: &Engine) -> std::result::Result<(), String> {
    if e.clipboard.clip_effects.is_empty() { Err("no clip effects have been copied".into()) } else { Ok(()) }
}

fn has_automation_clipboard(e: &Engine) -> std::result::Result<(), String> {
    if e.clipboard.automation.iter().flatten().any(|l| !l.points.is_empty()) { Ok(()) } else { Err("no automation has been copied".into()) }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "edit.cut_pan_automation",
            "Pan Automation",
            ["Edit", "Cut Special"],
            None,
            "{tracks?, start?, end?} — cuts pan automation only to the clipboard",
            has_range,
            |e, p| auto_copy(e, p, Lanes::Pan, true, "edit.cut_pan_automation")
        ),
        cmd!(
            "edit.cut_plugin_automation",
            "Plugin Automation",
            ["Edit", "Cut Special"],
            None,
            "{tracks?, start?, end?} — cuts plug-in automation only",
            has_range,
            |e, p| auto_copy(e, p, Lanes::Plugin, true, "edit.cut_plugin_automation")
        ),
        cmd!(noundo "edit.copy_all_automation", "All Automation", ["Edit", "Copy Special"], None, "{tracks?, start?, end?} — copies automation only (no clips)", has_range, |e, p| auto_copy(e, p, Lanes::All, false, "edit.copy_all_automation")),
        cmd!(noundo "edit.copy_pan_automation", "Pan Automation", ["Edit", "Copy Special"], None, "{tracks?, start?, end?}", has_range, |e, p| auto_copy(e, p, Lanes::Pan, false, "edit.copy_pan_automation")),
        cmd!(noundo "edit.copy_plugin_automation", "Plugin Automation", ["Edit", "Copy Special"], None, "{tracks?, start?, end?}", has_range, |e, p| auto_copy(e, p, Lanes::Plugin, false, "edit.copy_plugin_automation")),
        cmd!(noundo "edit.copy_clip_gain", "Clip Gain", ["Edit", "Copy Special"], None, "{tracks?, start?, end?} — copies the clip gain curve under the selection", has_range, copy_clip_gain),
        cmd!(
            "edit.paste_clip_gain",
            "Clip Gain",
            ["Edit", "Paste Special"],
            None,
            "{tracks?, at?} — tick-based tracks paste at corresponding beat positions, sample tracks retain sample offsets",
            has_clip_gain_clipboard,
            paste_clip_gain
        ),
        cmd!(noundo "edit.copy_clip_effects", "Clip Effects", ["Edit", "Copy Special"], None, "{clips?} — copies the first clip's clip-effect settings", has_selection, |e, p| clip_effects(e, p, true, false, "edit.copy_clip_effects")),
        cmd!(
            "edit.cut_clip_effects",
            "Clip Effects",
            ["Edit", "Cut Special"],
            None,
            "{clips?} — copies then removes clip-effect settings",
            has_selection,
            |e, p| clip_effects(e, p, true, true, "edit.cut_clip_effects")
        ),
        cmd!(
            "edit.clear_clip_effects",
            "Clip Effects",
            ["Edit", "Clear Special"],
            None,
            "{clips?} — removes clip-effect settings (and bypass)",
            has_selection,
            |e, p| clip_effects(e, p, false, true, "edit.clear_clip_effects")
        ),
        cmd!("edit.paste_clip_effects", "Paste Clip Effects", [], None, "{clips?}", has_clip_effects_clipboard, paste_clip_effects),
        cmd!(
            "edit.paste_merge_midi",
            "Merge MIDI",
            ["Edit", "Paste Special"],
            None,
            "{tracks?, at?} — merges copied MIDI notes into existing MIDI clips instead of replacing them",
            has_clipboard,
            paste_merge_midi
        ),
        cmd!(
            "edit.paste_merge_markers",
            "Merge Markers",
            ["Edit", "Paste Special"],
            None,
            "{at?, ruler?: 1..5} — adds copied markers at the insertion point, optionally assigning them to one ruler",
            has_marker_clipboard,
            paste_merge_markers
        ),
        cmd!(noundo "edit.copy_ruler_markers", "Copy Markers from Ruler", [], None, "{ruler: 1..5, start?, end?}", always, copy_ruler_markers),
        cmd!(
            "edit.paste_merge_automation",
            "Merge Automation",
            ["Edit", "Paste Special"],
            None,
            "{tracks?, at?} — merges clipboard points into matching lanes; copied values win at matching times",
            has_automation_clipboard,
            paste_merge_automation
        ),
        cmd!(
            "edit.paste_to_current_automation",
            "To Current Automation Type",
            ["Edit", "Paste Special"],
            None,
            "{tracks?, at?, param?} — pastes one nonempty lane per copied track into the shown lane or `param` of the same control family",
            has_automation_clipboard,
            paste_to_current_automation
        ),
        cmd!(noundo "edit.play_timeline", "Play Timeline", ["Edit", "Selection"], None, "{} — plays the timeline selection", always, |e, _| {
            let s = e.session();
            let r = if s.edit.timeline_selection.is_empty() { s.edit.selection } else { s.edit.timeline_selection };
            e.transport_requests.push(TransportRequest::Locate(r.start));
            e.transport_requests.push(TransportRequest::Play);
            Ok(json!({"start": r.start, "end": r.end}))
        }),
        cmd!(
            "edit.duplicate_extend",
            "Duplicate and Extend Edit",
            ["Edit", "Selection"],
            None,
            "{tracks?, start?, end?} — duplicates the selection and extends the selection over the copy",
            has_range,
            duplicate_extend
        ),
        cmd!(noundo "edit.extend_up_to_members", "Extend Edit Up to Members", ["Edit", "Selection"], None, "{} — adds the parent folder of each selected member and its members", has_selection, |e, _| extend_members(e, true)),
        cmd!(noundo "edit.extend_down_to_members", "Extend Edit Down to Members", ["Edit", "Selection"], None, "{} — adds the members of selected folder tracks (recursively)", has_selection, |e, _| extend_members(e, false)),
        cmd!(noundo "edit.marker_lane_move_up", "Move Edit Selection To Marker Lane Above", ["Edit", "Selection"], None, "{} — the selection's marker ruler lane (1..5) moves up", always, |e, _| marker_lane(e, -1, false)),
        cmd!(noundo "edit.marker_lane_move_down", "Move Edit Selection To Marker Lane Below", ["Edit", "Selection"], None, "{}", always, |e, _| marker_lane(e, 1, false)),
        cmd!(noundo "edit.marker_lane_extend_up", "Extend Edit Selection To Marker Lane Above", ["Edit", "Selection"], None, "{} — adds the marker ruler lane above to the selection", always, |e, _| marker_lane(e, -1, true)),
        cmd!(noundo "edit.marker_lane_extend_down", "Extend Edit Selection To Marker Lane Below", ["Edit", "Selection"], None, "{}", always, |e, _| marker_lane(e, 1, true)),
        cmd!(
            "edit.space_clips",
            "Space Clips…",
            ["Edit"],
            None,
            "{clips?, gap?: samples|{seconds} (default 0), mode?: end_to_start|start_to_start}",
            has_selection,
            space_clips
        ),
        cmd!(
            "edit.snap_next",
            "Next",
            ["Edit", "Snap to"],
            None,
            "{clips?} — moves each clip so its end meets the start of the next clip",
            has_selection,
            |e, p| snap(e, p, true)
        ),
        cmd!(
            "edit.snap_previous",
            "Previous",
            ["Edit", "Snap to"],
            None,
            "{clips?} — moves each clip so its start meets the end of the previous clip",
            has_selection,
            |e, p| snap(e, p, false)
        ),
        cmd!(
            "edit.copy_to_target_playlist",
            "Target Playlist",
            ["Edit", "Copy Selection to..."],
            Some("Alt+Shift+Up"),
            "{tracks?, start?, end?, show_target?: false} — copies the selection into each track's target playlist",
            has_range,
            |e, p| to_playlist(e, p, Dest::Target, false, "edit.copy_to_target_playlist")
        ),
        cmd!(
            "edit.copy_to_duplicate_playlist",
            "Duplicate of Main Playlist",
            ["Edit", "Copy Selection to..."],
            None,
            "{tracks?, start?, end?}",
            has_range,
            |e, p| to_playlist(e, p, Dest::Duplicate, false, "edit.copy_to_duplicate_playlist")
        ),
        cmd!(
            "edit.move_to_target_playlist",
            "Target Playlist",
            ["Edit", "Move Selection to..."],
            Some("Alt+Shift+T"),
            "{tracks?, start?, end?, show_target?: false} — copies to the target playlist and clears it from the main",
            has_range,
            |e, p| to_playlist(e, p, Dest::Target, true, "edit.move_to_target_playlist")
        ),
        cmd!(
            "edit.move_to_new_playlist",
            "New Playlist",
            ["Edit", "Move Selection to..."],
            Some("Alt+Shift+N"),
            "{tracks?, start?, end?}",
            has_range,
            |e, p| to_playlist(e, p, Dest::New, true, "edit.move_to_new_playlist")
        ),
        cmd!(
            "edit.move_to_duplicate_playlist",
            "Duplicate of Main Playlist",
            ["Edit", "Move Selection to..."],
            None,
            "{tracks?, start?, end?}",
            has_range,
            |e, p| to_playlist(e, p, Dest::Duplicate, true, "edit.move_to_duplicate_playlist")
        ),
        cmd!(
            "edit.tce_to_timeline",
            "TCE Edit to Timeline Selection",
            ["Edit"],
            None,
            "{clip?, clips?, start?, end?} — stretches audio to fit the timeline selection with one shared ratio (pitch preserved)",
            has_selection,
            tce
        ),
        cmd!(
            "edit.automation_coalesce_volume_to_clip_gain",
            "Coalesce Volume Automation to Clip Gain",
            ["Edit", "Automation"],
            None,
            "{tracks?} — folds the whole volume curve into clip gain; the fader goes to 0 dB",
            has_selection,
            coalesce_volume_to_clip_gain
        ),
        cmd!(
            "edit.automation_coalesce_clip_gain_to_volume",
            "Coalesce Clip Gain to Volume Automation",
            ["Edit", "Automation"],
            None,
            "{tracks?} — folds all clip gain into volume automation",
            has_selection,
            coalesce_clip_gain_to_volume
        ),
        cmd!(
            "edit.automation_trim_to_all",
            "Trim to All Enabled",
            ["Edit", "Automation"],
            None,
            "{tracks?, start?, end?} — offsets every enabled lane in the selection so it starts at the current control value",
            has_range,
            |e, p| trim_glide(e, p, TrimEdit::Trim, false, "edit.automation_trim_to_all")
        ),
        cmd!(
            "edit.automation_glide_to_all",
            "Glide to All Enabled",
            ["Edit", "Automation"],
            None,
            "{tracks?, start?, end?, hold_to_next?: bool} — ramps each enabled lane to the current value at the end",
            has_range,
            |e, p| trim_glide(e, p, TrimEdit::Glide, false, "edit.automation_glide_to_all")
        ),
        cmd!(
            "edit.automation_glide_and_hold",
            "Glide and Hold to Next Breakpoint",
            ["Edit", "Automation"],
            None,
            "{tracks?, start?, end?} — holds each glided value until its next existing breakpoint",
            has_range,
            |e, p| trim_glide(e, p, TrimEdit::GlideAndHold, false, "edit.automation_glide_and_hold")
        ),
        cmd!(
            "edit.automation_glide_pan",
            "Glide Pan Only",
            ["Edit", "Automation"],
            None,
            "{tracks?, start?, end?, hold_to_next?: bool}",
            has_range,
            |e, p| trim_glide(e, p, TrimEdit::Glide, true, "edit.automation_glide_pan")
        ),
    ]
}

fn shuffle(s: &Session) -> bool {
    s.edit.edit_mode == EditMode::Shuffle
}

fn nonempty_range(e: &Engine, p: &Value, id: &str) -> Result<Range> {
    let r = range_param(e, id, p)?;
    if r.is_empty() { Err(bad(id, "the selection is empty")) } else { Ok(r) }
}

pub(super) fn cut_all_automation(e: &mut Engine, p: &Value) -> Result<Value> {
    auto_copy(e, p, Lanes::All, true, "edit.cut_all_automation")
}

fn auto_copy(e: &mut Engine, p: &Value, which: Lanes, cut: bool, id: &str) -> Result<Value> {
    let tracks = tracks_required(e, id, p)?;
    let r = nonempty_range(e, p, id)?;
    let mut cb = Clipboard { automation_only: true, ..Clipboard::of_range(e.session(), r) };
    let mut lanes_n = 0;
    for t in &tracks {
        cb.tracks.push(Vec::new());
        let lanes: Vec<AutomationLane> = e
            .session()
            .track(*t)
            .map(|tr| {
                tr.automation
                    .iter()
                    .filter(|l| which.hit(&l.param) && !l.points.is_empty())
                    .map(|l| {
                        let mut out = AutomationLane::new(l.param.clone());
                        out.enabled = l.enabled;
                        let (_, _, def) = l.param.range();
                        out.set_point(0, l.value_at(r.start, def));
                        for pt in l.points.iter().filter(|pt| pt.at > r.start && pt.at < r.end) {
                            out.set_point(pt.at - r.start, pt.value);
                        }
                        out.set_point(r.len() - 1, l.value_at(r.end - 1, def));
                        out
                    })
                    .collect()
            })
            .unwrap_or_default();
        lanes_n += lanes.len();
        cb.automation.push(lanes);
    }
    if cut {
        let s = e.session_mut();
        for t in &tracks {
            if let Some(tr) = s.track_mut(*t) {
                for l in tr.automation.iter_mut().filter(|l| which.hit(&l.param)) {
                    l.clear_range(r.start, r.end);
                }
            }
        }
    }
    e.clipboard = cb;
    Ok(json!({"lanes": lanes_n, "length": r.len()}))
}

pub(super) fn copy_clip_gain(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.copy_clip_gain";
    let tracks = tracks_required(e, id, p)?;
    let r = nonempty_range(e, p, id)?;
    let s = e.session();
    let mut out = Vec::new();
    for t in &tracks {
        let mut env: Vec<(Samples, f32)> = Vec::new();
        for c in s.track(*t).map(|tr| tr.clips()).unwrap_or(&[]) {
            let Some(i) = c.range().intersect(&r) else { continue };
            env.push((i.start - r.start, clip_db(c, i.start - c.start)));
            for &(o, _) in &c.gain_env {
                let at = c.start + o;
                if at > i.start && at < i.end - 1 {
                    env.push((at - r.start, clip_db(c, o)));
                }
            }
            env.push((i.end - 1 - r.start, clip_db(c, i.end - 1 - c.start)));
        }
        env.sort_by_key(|x| x.0);
        env.dedup_by_key(|x| x.0);
        out.push(env);
    }
    let n = out.iter().map(Vec::len).sum::<usize>();
    let origin = s.tempo.samples_to_ticks_f(r.start, s.sample_rate);
    let tick = |sample: Samples| s.tempo.samples_to_ticks_f(sample, s.sample_rate) - origin;
    let musical = crate::ClipGainMusicalTiming {
        duration: tick(r.end),
        offsets: out.iter().map(|lane| lane.iter().map(|(at, _)| tick(r.start.saturating_add(*at))).collect()).collect(),
    };
    e.clipboard = Clipboard { length: r.len(), clip_gain: out, clip_gain_musical: Some(musical), ..Clipboard::default() };
    Ok(json!({"points": n, "length": r.len()}))
}

fn paste_clip_gain(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.paste_clip_gain";
    let tracks = tracks_required(e, id, p)?;
    let s = e.session();
    let at = position_param(e, id, p, "at")?.unwrap_or(s.edit.selection.start);
    let cb = e.clipboard.clone();
    let sample_span = Range::new(at, at.saturating_add(cb.length.max(1)));
    let musical = if tracks.iter().any(|id| s.track(*id).is_some_and(|track| track.ticks_timebase)) { musical_gain_paste(s, &cb, at) } else { None };
    let s = e.session_mut();
    let mut n = 0;
    for (i, t) in tracks.into_iter().enumerate() {
        let Some(track) = s.track_mut(t) else { continue };
        let beat_paste = musical.as_ref().filter(|_| track.ticks_timebase);
        let (paste, lanes) = beat_paste.map_or((sample_span, &cb.clip_gain), |(range, lanes)| (*range, lanes));
        let Some(env) = lanes.get(i % lanes.len().max(1)).filter(|env| !env.is_empty()) else { continue };
        let Some(pl) = track.playlist_mut() else { continue };
        for c in pl.clips.iter_mut().filter(|c| c.range().overlaps(&paste)) {
            let Some(ov) = c.range().intersect(&paste) else { continue };
            paste_gain_span(c, ov, paste.start, env, beat_paste.is_some());
            n += 1;
        }
    }
    Ok(json!({"clips": n}))
}

type GainLanes = Vec<Vec<(Samples, f32)>>;

fn musical_gain_paste(s: &Session, cb: &Clipboard, at: Samples) -> Option<(Range, GainLanes)> {
    let timing = cb.clip_gain_musical.as_ref()?;
    if timing.offsets.len() != cb.clip_gain.len() {
        return None;
    }
    let origin = s.tempo.samples_to_ticks_f(at, s.sample_rate);
    let map = |ticks: f64| {
        if ticks == 0.0 { at } else { fractional_tick_as_sample(s, origin + ticks) }
    };
    let end = map(timing.duration).max(at.saturating_add(1));
    let lanes = cb
        .clip_gain
        .iter()
        .zip(&timing.offsets)
        .map(|(points, offsets)| {
            let mut lane: Vec<_> = points.iter().zip(offsets).map(|((_, db), tick)| (map(*tick).clamp(at, end - 1) - at, *db)).collect();
            lane.dedup_by_key(|(sample, _)| *sample);
            lane
        })
        .collect();
    Some((Range::new(at, end), lanes))
}

fn fractional_tick_as_sample(s: &Session, tick: f64) -> Samples {
    let floor = tick.floor();
    let lower = s.tempo.tick_to_samples(floor as i64, s.sample_rate);
    let upper = s.tempo.tick_to_samples((floor as i64).saturating_add(1), s.sample_rate);
    let estimate = lower.saturating_add(((upper - lower) as f64 * (tick - floor)).round() as Samples);
    // The public tick landmarks are already rounded to samples. Pick the closest real musical
    // position around the interpolated estimate, including immediately beside a tempo event.
    [estimate, estimate.saturating_sub(1), estimate.saturating_add(1)]
        .into_iter()
        .min_by(|&a, &b| {
            let distance = |sample| (s.tempo.samples_to_ticks_f(sample, s.sample_rate) - tick).abs();
            distance(a).total_cmp(&distance(b))
        })
        .unwrap_or(estimate)
}

fn paste_gain_span(c: &mut Clip, overlap: Range, anchor: Samples, env: &[(Samples, f32)], musical: bool) {
    let (a, b) = (overlap.start - c.start, overlap.end - c.start);
    // Keep the existing curve outside the paste range, anchored at its edges.
    let mut pts: Vec<_> = c.gain_env.iter().map(|&(o, _)| o).chain([0, c.length]).filter(|&o| o < a || o > b).map(|o| (o, clip_db(c, o))).collect();
    if a > 0 {
        pts.push((a - 1, clip_db(c, a - 1)));
    }
    if b < c.length {
        pts.push((b, clip_db(c, b)));
    }
    pts.extend(env.iter().filter_map(|&(offset, db)| {
        let relative = anchor.saturating_add(offset).saturating_sub(c.start);
        (a <= relative && relative < b).then_some((relative, db))
    }));
    if musical {
        // A clip may begin or end between two copied breakpoints. Apply their interpolated gain
        // at both audible edges so the continuous beat-relative pattern spans the edit.
        for time in [a, b - 1] {
            let offset = c.start.saturating_add(time).saturating_sub(anchor);
            pts.push((time, super::more_util::env_db(env, offset)));
        }
    }
    set_clip_env(c, pts);
}

fn fx_prefix(c: ClipId) -> String {
    format!("clip_fx.{}.", c.0)
}

fn clip_effects(e: &mut Engine, p: &Value, copy: bool, remove: bool, id: &str) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let first = *ids.first().ok_or_else(|| bad(id, "select a clip"))?;
    if copy {
        let pre = fx_prefix(first);
        let fx: Vec<(String, f64)> =
            e.session().edit.values.iter().filter_map(|(k, v)| k.strip_prefix(&pre).map(|name| (name.to_string(), *v))).collect();
        if fx.is_empty() {
            return Err(bad(id, "the clip has no clip effects"));
        }
        e.clipboard = Clipboard { clip_effects: fx, ..Clipboard::default() };
    }
    let mut removed = 0;
    if remove {
        let s = e.session_mut();
        for c in &ids {
            let pre = fx_prefix(*c);
            let before = s.edit.values.len();
            s.edit.values.retain(|k, _| !k.starts_with(&pre));
            removed += before - s.edit.values.len();
            s.edit.set_flag(&format!("clip_fx.bypass.{}", c.0), false);
        }
    }
    Ok(json!({"clips": ids.len(), "copied": e.clipboard.clip_effects.len(), "removed": removed}))
}

fn paste_clip_effects(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    if ids.is_empty() {
        return Err(bad("edit.paste_clip_effects", "select a clip"));
    }
    let fx = e.clipboard.clip_effects.clone();
    let s = e.session_mut();
    for c in &ids {
        let pre = fx_prefix(*c);
        s.edit.values.retain(|k, _| !k.starts_with(&pre));
        for (k, v) in &fx {
            s.edit.values.insert(format!("{pre}{k}"), *v);
        }
    }
    Ok(json!({"clips": ids.len()}))
}

fn retain_midi_window(sequence: &mut soundcraft_midi::Sequence, end: i64) {
    let window = 0..end;
    sequence.notes.retain_mut(|note| {
        if !window.contains(&note.start) {
            return false;
        }
        note.length = note.length.min(end - note.start);
        true
    });
    sequence.ctrls.retain(|event| window.contains(&event.tick));
    sequence.sysex.retain(|event| window.contains(&event.tick));
}

fn paste_merge_midi(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.paste_merge_midi";
    let tracks = tracks_required(e, id, p)?;
    let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
    let cb = super::edit::clipboard_for_paste(e);
    let s = e.session_mut();
    let tempo = s.tempo.clone();
    let sr = s.sample_rate;
    let mut merged = 0;
    let mut placed = 0;
    for (i, t) in tracks.iter().enumerate() {
        let Some(clips) = cb.tracks.get(i % cb.tracks.len().max(1)) else { continue };
        for source in clips {
            let mut c = source.clone();
            let pos = at.saturating_add(c.start);
            let ClipContent::Midi { sequence } = &mut c.content else {
                c.id = s.new_clip_id();
                c.start = pos;
                ops::place_clip(s, *t, c);
                placed += 1;
                continue;
            };
            let paste_tick = tempo.samples_to_ticks(pos, sr);
            let sample_end = pos.saturating_add(c.length);
            let ticks = cb.midi_tick_lengths.get(&c.id).copied().unwrap_or_else(|| tempo.samples_to_ticks(sample_end, sr).saturating_sub(paste_tick));
            retain_midi_window(sequence, ticks);
            // At a slower destination tempo the same musical window needs more samples.
            let want_end = sample_end.max(tempo.tick_to_samples(paste_tick.saturating_add(ticks), sr));
            let target = s.track(*t).and_then(|tr| {
                let host = tr.clips().iter().find(|x| matches!(x.content, ClipContent::Midi { .. }) && x.range().contains(pos))?;
                let next_start = tr.clips().iter().filter(|x| x.start > host.start && x.id != host.id).map(|x| x.start).min();
                Some((host.id, host.start, next_start))
            });
            match target {
                Some((hid, hstart, next_start)) => {
                    let diff = paste_tick - tempo.samples_to_ticks(hstart, sr);
                    let limit = next_start.unwrap_or(Samples::MAX);
                    if let Some(h) = s.find_clip_mut(hid)
                        && let ClipContent::Midi { sequence: hs } = &mut h.content
                    {
                        for mut n in sequence.notes.drain(..) {
                            n.start = n.start.saturating_add(diff);
                            hs.notes.push(n);
                        }
                        for mut cc in sequence.ctrls.drain(..) {
                            cc.tick = cc.tick.saturating_add(diff);
                            hs.ctrls.push(cc);
                        }
                        for mut event in sequence.sysex.drain(..) {
                            event.tick = event.tick.saturating_add(diff);
                            hs.sysex.push(event);
                        }
                        hs.sort();
                        if want_end > h.end() {
                            h.trim_end_to(want_end.min(limit));
                        }
                        merged += 1;
                    }
                }
                None => {
                    // Only extend through empty space. Keep the existing placement behavior
                    // inside the original sample range and preserve material beyond it.
                    if want_end > sample_end
                        && let Some(track) = s.track(*t)
                    {
                        let limit = track.clips().iter().filter(|other| other.end() > sample_end).map(|other| other.start.max(sample_end)).min();
                        c.length = want_end.min(limit.unwrap_or(Samples::MAX)).saturating_sub(pos);
                    }
                    c.id = s.new_clip_id();
                    c.start = pos;
                    ops::place_clip(s, *t, c);
                    placed += 1;
                }
            }
        }
    }
    e.clipboard = cb;
    Ok(json!({"merged": merged, "placed": placed}))
}

#[derive(PartialEq, Eq)]
enum AutomationFamily {
    ContinuousMixer,
    SwitchedMixer,
    Plugin,
}

fn automation_family(param: &AutoParam) -> AutomationFamily {
    match param {
        AutoParam::Volume | AutoParam::SendLevel(_) | AutoParam::Pan(_) | AutoParam::SendPan(_) => AutomationFamily::ContinuousMixer,
        AutoParam::Mute | AutoParam::SendMute(_) => AutomationFamily::SwitchedMixer,
        AutoParam::Plugin { .. } => AutomationFamily::Plugin,
    }
}

fn map_value(v: f32, from: &AutoParam, to: &AutoParam) -> f32 {
    let (a0, a1, _) = from.range();
    let (b0, b1, _) = to.range();
    let finite = |x: f32, y: f32| x > f32::MIN && y < f32::MAX && y > x;
    if from == to || !finite(a0, a1) || !finite(b0, b1) {
        return v;
    }
    b0 + (v - a0) / (a1 - a0) * (b1 - b0)
}

fn paste_merge_automation(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.paste_merge_automation";
    let tracks = tracks_required(e, id, p)?;
    has_automation_clipboard(e).map_err(|why| bad(id, why))?;
    let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
    let automation = e.clipboard.automation.clone();
    let s = e.session_mut();
    let mut written = 0;
    for (i, track) in tracks.iter().enumerate() {
        let Some(sources) = automation.get(i % automation.len().max(1)) else { continue };
        let Some(track) = s.track_mut(*track) else { continue };
        for source in sources {
            let (Some(first), Some(last)) = (source.points.first(), source.points.last()) else { continue };
            let lane = track.lane_mut(&source.param);
            let start = lane.points.partition_point(|pt| pt.at < at.saturating_add(first.at));
            let end = lane.points.partition_point(|pt| pt.at <= at.saturating_add(last.at));
            // Merge the overlapping slice in order without shifting the lane for each point.
            let mut existing = lane.points[start..end].iter().copied().peekable();
            let mut merged = Vec::<soundcraft_model::AutomationPoint>::with_capacity(end - start + source.points.len());
            for copied in &source.points {
                let pos = at.saturating_add(copied.at);
                while let Some(point) = existing.next_if(|pt| pt.at <= pos) {
                    if point.at != pos {
                        merged.push(point);
                    }
                }
                if let Some(point) = merged.last_mut().filter(|pt| pt.at == pos) {
                    point.value = copied.value;
                } else {
                    merged.push(soundcraft_model::AutomationPoint { at: pos, value: copied.value });
                }
                written += 1;
            }
            merged.extend(existing);
            lane.points.splice(start..end, merged);
        }
    }
    Ok(json!({"points": written}))
}

fn paste_to_current_automation(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.paste_to_current_automation";
    let tracks = tracks_required(e, id, p)?;
    let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
    let forced = match str_param(p, "param") {
        Some(x) => Some(AutoParam::parse(x).ok_or_else(|| bad(id, format!("unknown automation param `{x}`")))?),
        None => None,
    };
    let mut destinations = Vec::new();
    for (i, target) in tracks.iter().enumerate() {
        let row = i % e.clipboard.automation.len().max(1);
        let Some(lanes) = e.clipboard.automation.get(row) else { continue };
        let mut populated = lanes.iter().enumerate().filter(|(_, lane)| !lane.points.is_empty());
        let Some((index, source)) = populated.next() else { continue };
        let Some(track) = e.session().track(*target) else { continue };
        if populated.next().is_some() {
            return Err(bad(id, format!("multiple copied automation lanes could map to {}", track.name)));
        }
        let dst = forced.clone().unwrap_or_else(|| AutoParam::parse(&track.view).unwrap_or(AutoParam::Volume));
        if automation_family(&source.param) != automation_family(&dst) {
            return Err(bad(id, format!("{} automation is incompatible with {} on {}", source.param.label(), dst.label(), track.name)));
        }
        destinations.push((*target, dst, row, index));
    }
    if destinations.is_empty() {
        return Ok(json!({"points": 0}));
    }

    let length = e.clipboard.length;
    let automation = e.clipboard.automation.clone();
    let s = e.session_mut();
    let mut written = 0;
    for (target, dst, row, index) in destinations {
        let Some(source) = automation.get(row).and_then(|lanes| lanes.get(index)) else { continue };
        let Some(track) = s.track_mut(target) else { continue };
        let lane = track.lane_mut(&dst);
        lane.clear_range(at, at.saturating_add(length));
        for pt in &source.points {
            lane.set_point(at.saturating_add(pt.at), map_value(pt.value, &source.param, &dst));
            written += 1;
        }
    }
    Ok(json!({"points": written}))
}

fn duplicate_extend(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.duplicate_extend";
    let tracks = tracks_required(e, id, p)?;
    let r = nonempty_range(e, p, id)?;
    let (sh, follow) = (shuffle(e.session()), e.session().edit.automation_follows_edit);
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let clips = ops::copy_range(s, *t, r);
        n += ops::paste(s, *t, r.end, &clips, r.len(), sh).map_err(|why| bad(id, why))?.len();
        if follow && let Some(tr) = s.track_mut(*t) {
            for l in &mut tr.automation {
                let pts: Vec<_> = l.points.iter().filter(|pt| r.contains(pt.at)).copied().collect();
                for pt in pts {
                    l.set_point(pt.at.saturating_add(r.len()), pt.value);
                }
            }
        }
    }
    s.edit.selection = Range::new(r.start, r.end.saturating_add(r.len()));
    if s.edit.link_timeline_edit {
        s.edit.timeline_selection = s.edit.selection;
    }
    Ok(json!({"clips": n, "selection": s.edit.selection}))
}

fn extend_members(e: &mut Engine, up: bool) -> Result<Value> {
    let s = e.session_mut();
    let mut set: std::collections::BTreeSet<u64> = s.edit.selected_tracks.iter().map(|t| t.0).collect();
    let mut roots: Vec<u64> = Vec::new();
    for t in &s.edit.selected_tracks {
        let Some(tr) = s.track(*t) else { continue };
        if up {
            if let Some(f) = tr.folder {
                set.insert(f.0);
                roots.push(f.0);
            }
        } else if tr.is_folder() {
            roots.push(tr.id.0);
        }
    }
    // Add members (recursively, bounded by the track count).
    let mut guard = 0;
    while let Some(f) = roots.pop() {
        guard += 1;
        if guard > s.tracks.len().saturating_mul(2) + 8 {
            break;
        }
        for tr in s.tracks.iter().filter(|x| x.folder.is_some_and(|p| p.0 == f)) {
            if set.insert(tr.id.0) && tr.is_folder() {
                roots.push(tr.id.0);
            }
        }
    }
    s.edit.selected_tracks = s.tracks.iter().filter(|t| set.contains(&t.id.0)).map(|t| t.id).collect();
    Ok(json!({"tracks": s.edit.selected_tracks}))
}

/// Marker ruler lanes (1..5) in the edit selection, kept in `selection.marker_lane.top/bottom`.
fn marker_lane(e: &mut Engine, dir: i64, extend: bool) -> Result<Value> {
    let s = e.session_mut();
    let top = s.edit.value("selection.marker_lane.top", 1.0).clamp(1.0, 5.0) as i64;
    let bottom = (s.edit.value("selection.marker_lane.bottom", top as f64).clamp(1.0, 5.0) as i64).max(top);
    let (top, bottom) = match (extend, dir < 0) {
        (false, true) => ((top - 1).max(1), (top - 1).max(1)),
        (false, false) => ((bottom + 1).min(5), (bottom + 1).min(5)),
        (true, true) => ((top - 1).max(1), bottom),
        (true, false) => (top, (bottom + 1).min(5)),
    };
    s.edit.values.insert("selection.marker_lane.top".into(), top as f64);
    s.edit.values.insert("selection.marker_lane.bottom".into(), bottom as f64);
    let r = s.edit.selection;
    let markers: Vec<u32> = s
        .markers
        .iter()
        .filter(|m| (top..=bottom).contains(&i64::from(m.ruler)) && (r.contains(m.start) || m.start == r.start))
        .map(|m| m.number)
        .collect();
    Ok(json!({"lanes": [top, bottom], "markers": markers}))
}

fn space_clips(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.space_clips";
    let ids = clip_ids_param(e, p);
    let gap = position_param(e, id, p, "gap")?.unwrap_or(0);
    let s2s = match str_param(p, "mode") {
        None | Some("end_to_start") => false,
        Some("start_to_start") => true,
        Some(m) => return Err(bad(id, format!("unknown mode `{m}`"))),
    };
    if ids.len() < 2 {
        return Err(bad(id, "select two or more clips"));
    }
    let s = e.session_mut();
    let track_ids: Vec<_> = s.tracks.iter().map(|t| t.id).collect();
    let mut moved = 0;
    for t in track_ids {
        let mut sel: Vec<Clip> = s
            .track(t)
            .map_or_else(Vec::new, |tr| tr.clips().iter().filter(|c| ids.contains(&c.id) && !c.time_locked && !c.edit_locked).cloned().collect());
        if sel.len() < 2 {
            continue;
        }
        sel.sort_by_key(|c| (c.start, c.id.0));
        if let Some(pl) = s.track_mut(t).and_then(|tr| tr.playlist_mut()) {
            pl.clips.retain(|c| !sel.iter().any(|x| x.id == c.id));
        }
        let mut cur = sel.first().map_or(0, |c| c.start);
        for mut c in sel {
            c.start = cur.max(0);
            cur = if s2s { c.start.saturating_add(gap) } else { c.end().saturating_add(gap) };
            ops::place_clip(s, t, c);
            moved += 1;
        }
    }
    Ok(json!({"clips": moved, "gap": gap}))
}

fn snap(e: &mut Engine, p: &Value, next: bool) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let mut order: Vec<(ClipId, Samples)> = ids.iter().filter_map(|id| s.find_clip(*id).map(|(_, c)| (*id, c.start))).collect();
    // Snap the clip nearest the destination first so neighbours stay put.
    order.sort_by_key(|x| if next { -x.1 } else { x.1 });
    let mut moved = 0;
    for (id, _) in order {
        let Some((t, c)) = s.find_clip(id).map(|(t, c)| (t, c.clone())) else { continue };
        // Selected neighbours are real destinations. Ignoring them made Snap to Next
        // pile every selected clip onto the same later clip, and Snap to Previous
        // leave the gap between the selected clips in place.
        let others = s.track(t).map(|tr| tr.clips().iter().filter(|x| x.id != id).cloned().collect::<Vec<_>>()).unwrap_or_default();
        let delta = if next {
            others.iter().filter(|x| x.start >= c.end()).map(|x| x.start).min().map(|st| st - c.end())
        } else {
            others.iter().filter(|x| x.end() <= c.start).map(Clip::end).max().map(|en| en - c.start)
        };
        if let Some(d) = delta.filter(|d| *d != 0) {
            moved += ops::move_clips(s, &[id], d, &[]);
        }
    }
    Ok(json!({"moved": moved}))
}

fn to_playlist(e: &mut Engine, p: &Value, dest: Dest, mv: bool, id: &str) -> Result<Value> {
    let show_target = dest == Dest::Target && bool_or(p, "show_target", false);
    let tracks = tracks_required(e, id, p)?;
    let r = nonempty_range(e, p, id)?;
    let sh = shuffle(e.session());
    let s = e.session_mut();
    let mut out = Vec::new();
    for t in &tracks {
        if s.track(*t).is_none_or(|tr| !tr.kind.has_playlist()) {
            continue;
        }
        let idx = match dest {
            Dest::Target => {
                let i = target_playlist(s, *t).ok_or_else(|| bad(id, "designate a target playlist first (Track › Designate as Target Playlist)"))?;
                if s.track(*t).is_some_and(|tr| tr.active_playlist == i) {
                    return Err(bad(id, "the target playlist is the main playlist"));
                }
                i
            }
            Dest::New | Dest::Duplicate => {
                let mut clips: Vec<Clip> =
                    if dest == Dest::Duplicate { s.track(*t).map(|tr| tr.clips().to_vec()).unwrap_or_default() } else { Vec::new() };
                for c in &mut clips {
                    c.id = s.new_clip_id();
                }
                let Some(tr) = s.track_mut(*t) else { continue };
                let name = format!("{}.{:02}", tr.name, tr.playlists.len() + 1);
                tr.playlists.push(Playlist { name, clips });
                tr.playlists.len() - 1
            }
        };
        // A move carries only what it clears from the main playlist; locked clips stay there.
        let clips = if mv { ops::take_range(s, *t, r) } else { ops::copy_range(s, *t, r) };
        let reveal = show_target && !clips.is_empty();
        let main = s.track(*t).map_or(0, |tr| tr.active_playlist);
        if let Some(tr) = s.track_mut(*t) {
            tr.active_playlist = idx;
        }
        for mut c in clips {
            c.id = s.new_clip_id();
            c.start = c.start.saturating_add(r.start);
            ops::place_clip(s, *t, c);
        }
        if let Some(tr) = s.track_mut(*t) {
            tr.active_playlist = main;
            if reveal && tr.view != "playlists" {
                tr.view = "playlists".into();
            }
        }
        if mv {
            ops::clear_range(s, *t, r, sh);
        }
        out.push(json!({"track": t, "playlist": idx}));
    }
    Ok(json!({"tracks": out}))
}

fn tce(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.tce_to_timeline";
    let target = {
        let st = position_param(e, id, p, "start")?;
        let en = position_param(e, id, p, "end")?;
        match (st, en) {
            (Some(a), Some(b)) => Range::new(a, b),
            _ => e.session().edit.timeline_selection,
        }
    };
    if target.is_empty() || target.start < 0 {
        return Err(bad(id, "make a timeline selection first"));
    }
    let audio: Vec<_> = clip_ids_param(e, p)
        .into_iter()
        .filter_map(|cid| e.session().find_clip(cid).filter(|(_, c)| c.is_audio()).map(|(t, c)| (t, c.clone())))
        .collect();
    match audio.as_slice() {
        [] => Err(bad(id, "select an audio clip")),
        [(track, clip)] => {
            let ratio = target.len() as f64 / clip.length.max(1) as f64;
            let s = e.session_mut();
            let fitted = fit_tce_clip(s, *track, id, clip, target, ratio)?;
            let source = fitted.source();
            replace_clip(s, *track, clip.id, fitted);
            s.edit.selected_clips = vec![clip.id];
            Ok(json!({"clip": clip.id, "source": source, "ratio": ratio}))
        }
        _ => tce_group(e, id, &audio, target),
    }
}

fn tce_group(e: &mut Engine, id: &str, audio: &[(TrackId, Clip)], target: Range) -> Result<Value> {
    let edit = e.session().edit.selection;
    let enclosing = audio.iter().map(|(_, clip)| clip.range()).reduce(|a, b| Range::new(a.start.min(b.start), a.end.max(b.end)));
    let Some(enclosing) = enclosing else { return Err(bad(id, "select an audio clip")) };
    let source = if edit.is_empty() { enclosing } else { edit };
    if source.is_empty() || enclosing.start < source.start || enclosing.end > source.end {
        return Err(bad(id, "the edit selection must cover all selected audio clips"));
    }
    let ratio = target.len() as f64 / source.len() as f64;
    let position = |at| target.start.saturating_add(soundcraft_time::to_samples((at - source.start) as f64 * ratio));
    let s = e.session_mut();
    let mut fitted = Vec::with_capacity(audio.len());
    for (track, clip) in audio {
        let span = Range::new(position(clip.start), position(clip.end()));
        fitted.push((*track, fit_tce_clip(s, *track, id, clip, span, ratio)?));
    }
    let selected: Vec<_> = fitted.iter().map(|(_, clip)| clip.id).collect();
    let old_ids: std::collections::HashSet<_> = selected.iter().copied().collect();
    let tracks: std::collections::HashSet<_> = fitted.iter().map(|(track, _)| *track).collect();
    let sources: Vec<_> = fitted.iter().map(|(_, clip)| clip.source()).collect();
    for track in s.tracks.iter_mut().filter(|track| tracks.contains(&track.id)) {
        if let Some(playlist) = track.playlist_mut() {
            playlist.clips.retain(|clip| !old_ids.contains(&clip.id));
        }
    }
    // Clear destinations before placing any fitted clips, preserving overlaps between them.
    ops::put_clips(s, fitted);
    super::tab::set_selection(s, target);
    s.edit.selected_clips = selected;
    Ok(json!({
        "clip": s.edit.selected_clips[0],
        "source": sources[0],
        "clips": s.edit.selected_clips,
        "sources": sources,
        "ratio": ratio
    }))
}

fn fit_tce_clip(s: &mut Session, track: TrackId, id: &str, clip: &Clip, span: Range, ratio: f64) -> Result<Clip> {
    if ops::locked(clip) {
        return Err(bad(id, "the clip is locked"));
    }
    let Some(source) = render_stretched_on_track(s, track, id, clip, span.len(), 1.0)? else { return Err(bad(id, "the clip's audio is not loaded")) };
    let scale = |x: Samples| soundcraft_time::to_samples(x as f64 * ratio);
    let mut fitted = clip.clone();
    fitted.content = ClipContent::Audio { source, offset: 0 };
    fitted.start = span.start;
    fitted.length = span.len();
    fitted.stretch = 1.0;
    fitted.gain_env = clip.gain_env.iter().map(|&(o, v)| (scale(o), v)).collect();
    fitted.fade_in.len = scale(clip.fade_in.len).clamp(0, fitted.length);
    fitted.fade_out.len = scale(clip.fade_out.len).clamp(0, fitted.length);
    fitted.sync_point = scale(clip.sync_point).clamp(0, fitted.length);
    Ok(fitted)
}

fn volume_at(lane: Option<&AutomationLane>, fader: f32, at: Samples) -> f32 {
    match lane {
        Some(l) if !l.points.is_empty() => l.value_at(at, fader),
        _ => fader,
    }
}

fn coalesce_volume_to_clip_gain(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.automation_coalesce_volume_to_clip_gain", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        if !tr.kind.has_playlist() || tr.kind.is_midi() {
            continue;
        }
        let lane = tr.lane(&AutoParam::Volume).cloned();
        let fader = tr.mixer.volume_db;
        let Some(pl) = tr.playlist_mut() else { continue };
        for c in pl.clips.iter_mut().filter(|c| c.is_audio()) {
            let mut offs: Vec<Samples> = vec![0, c.length];
            offs.extend(c.gain_env.iter().map(|x| x.0));
            if let Some(l) = &lane {
                offs.extend(l.points.iter().filter(|pt| c.range().contains(pt.at)).map(|pt| pt.at - c.start));
            }
            offs.sort_unstable();
            offs.dedup();
            let pts: Vec<(Samples, f32)> = offs.iter().map(|&o| (o, clip_db(c, o) + volume_at(lane.as_ref(), fader, c.start + o))).collect();
            set_clip_env(c, pts);
            n += 1;
        }
        tr.automation.retain(|l| l.param != AutoParam::Volume);
        tr.mixer.volume_db = 0.0;
    }
    Ok(json!({"clips": n}))
}

fn coalesce_clip_gain_to_volume(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "edit.automation_coalesce_clip_gain_to_volume", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        let clips: Vec<Clip> = tr.clips().iter().filter(|c| c.is_audio() && (c.gain_db != 0.0 || !c.gain_env.is_empty())).cloned().collect();
        if clips.is_empty() {
            continue;
        }
        let lane = tr.lane(&AutoParam::Volume).cloned();
        let fader = tr.mixer.volume_db;
        let mut times: Vec<Samples> = lane.as_ref().map(|l| l.points.iter().map(|pt| pt.at).collect()).unwrap_or_default();
        for c in &clips {
            times.push(c.start);
            times.push(c.end() - 1);
            times.extend(c.gain_env.iter().map(|x| c.start + x.0));
        }
        times.sort_unstable();
        times.dedup();
        let gain_at = |at: Samples| clips.iter().find(|c| c.range().contains(at)).map_or(0.0, |c| clip_db(c, at - c.start));
        let pts: Vec<(Samples, f32)> = times.iter().map(|&at| (at, volume_at(lane.as_ref(), fader, at) + gain_at(at))).collect();
        let l = tr.lane_mut(&AutoParam::Volume);
        l.points.clear();
        for (at, v) in pts {
            l.set_point(at.max(0), v);
        }
        if let Some(pl) = tr.playlist_mut() {
            for c in pl.clips.iter_mut().filter(|c| clips.iter().any(|x| x.id == c.id)) {
                c.gain_db = 0.0;
                c.gain_env.clear();
                n += 1;
            }
        }
    }
    Ok(json!({"clips": n}))
}

/// The automation parameters a trim/glide over a range touches on `tr`.
fn trim_params(tr: &soundcraft_model::Track, pan_only: bool) -> Vec<AutoParam> {
    let mut params: Vec<AutoParam> = tr
        .automation
        .iter()
        .filter(|l| l.enabled && !matches!(l.param, AutoParam::Mute | AutoParam::SendMute(_)))
        .filter(|l| !pan_only || matches!(l.param, AutoParam::Pan(_)))
        .map(|l| l.param.clone())
        .collect();
    if pan_only {
        for i in 0..tr.mixer.pan.len().min(2) {
            let pp = AutoParam::Pan(i as u8);
            if !params.contains(&pp) {
                params.push(pp);
            }
        }
    }
    params
}

/// Trim (shift the points inside `r` by the change at its end) or glide (ramp across `r`) one lane.
fn trim_lane(tr: &mut soundcraft_model::Track, param: &AutoParam, r: Range, edit: TrimEdit) {
    let cur = super::mix::current_value(tr, param);
    let (lo, hi, _) = param.range();
    let l = tr.lane_mut(param);
    let before = l.value_at(r.start - 1, cur);
    let after = l.value_at(r.end, cur);
    let from = l.value_at(r.start, cur);
    if edit != TrimEdit::Trim {
        let restore = match edit {
            TrimEdit::GlideAndHold => {
                let next = l.points.partition_point(|point| point.at <= r.end);
                let hold = l.points.get(next).map(|point| point.at - 1).filter(|at| *at > r.end);
                // Use the last sample before the next breakpoint so the original point stays
                // exact and the destination does not ramp toward it prematurely.
                l.clear_range(r.start, r.end.saturating_add(1));
                hold.map(|at| (at, cur))
            }
            _ => {
                l.clear_range(r.start, r.end.saturating_add(2));
                Some((r.end.saturating_add(1), after))
            }
        };
        if r.start > 0 {
            l.set_point(r.start - 1, before);
        }
        l.set_point(r.start, from);
        l.set_point(r.end, cur);
        if let Some((at, value)) = restore {
            l.set_point(at, value);
        }
    } else {
        let delta = cur - from;
        let last = l.value_at(r.end - 1, cur);
        if r.start > 0 {
            l.set_point(r.start - 1, before);
        }
        l.set_point(r.start, from);
        l.set_point(r.end - 1, last);
        l.set_point(r.end, after);
        for pt in l.points.iter_mut().filter(|pt| pt.at >= r.start && pt.at < r.end) {
            pt.value = (pt.value + delta).clamp(lo, hi);
        }
    }
}

fn trim_glide(e: &mut Engine, p: &Value, mut edit: TrimEdit, pan_only: bool, id: &str) -> Result<Value> {
    if edit == TrimEdit::Glide
        && let Some(value) = p.get("hold_to_next")
        && value.as_bool().ok_or_else(|| bad(id, "`hold_to_next` must be a boolean"))?
    {
        edit = TrimEdit::GlideAndHold;
    }
    let tracks = tracks_required(e, id, p)?;
    let r = nonempty_range(e, p, id)?;
    let s = e.session_mut();
    let mut lanes = 0;
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        for param in trim_params(tr, pan_only) {
            trim_lane(tr, &param, r, edit);
            lanes += 1;
        }
    }
    Ok(json!({"lanes": lanes}))
}

fn has_marker_clipboard(e: &Engine) -> std::result::Result<(), String> {
    if e.clipboard.markers.is_empty() { Err("no markers on the clipboard".into()) } else { Ok(()) }
}

fn marker_ruler_param(p: &Value, command: &str) -> Result<Option<u8>> {
    let Some(ruler) = p.get("ruler") else { return Ok(None) };
    let ruler = ruler.as_u64().filter(|r| (1..=5).contains(r)).ok_or_else(|| bad(command, "`ruler` must be an integer from 1 to 5"))?;
    Ok(Some(ruler as u8))
}

fn active_ruler_range(s: &Session) -> Range {
    if s.edit.link_timeline_edit { s.edit.selection } else { s.edit.timeline_selection }
}

fn copy_ruler_markers(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.copy_ruler_markers";
    let ruler = marker_ruler_param(p, id)?.ok_or_else(|| bad(id, "`ruler` required"))?;
    let s = e.session();
    let range = if p.get("start").is_some() || p.get("end").is_some() { range_param(e, id, p)? } else { active_ruler_range(s) };
    let markers = super::ruler_markers_in_range(s, ruler, range)
        .map(|m| {
            let mut m = m.clone();
            m.start = m.start.saturating_sub(range.start);
            m.end = m.end.saturating_sub(range.start);
            m
        })
        .collect();
    e.clipboard.markers = markers;
    Ok(json!({"copied": e.clipboard.markers.len()}))
}

fn paste_merge_markers(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "edit.paste_merge_markers";
    if e.clipboard.markers.is_empty() {
        return Err(bad(id, "no markers on the clipboard (copy a range that contains markers)"));
    }
    let target = marker_ruler_param(p, id)?;
    let s = e.session();
    let insertion = if target.is_some() { active_ruler_range(s).start } else { s.edit.selection.start };
    let at = position_param(e, id, p, "at")?.unwrap_or(insertion).max(0);
    let copied = e.clipboard.markers.clone();
    if target.is_some() && copied.iter().any(|m| at.saturating_add(m.end) > soundcraft_time::MAX_POSITION) {
        return Err(bad(id, "the pasted markers would exceed the end of the timeline"));
    }
    let s = e.session_mut();
    let mut added = 0;
    for m in copied {
        let start = at.saturating_add(m.start);
        let ruler = target.unwrap_or(m.ruler);
        if s.markers.iter().any(|x| {
            let existing_ruler = if target.is_some() { x.ruler.max(1) } else { x.ruler };
            x.start == start && x.name == m.name && existing_ruler == ruler && (target.is_none() || x.track.is_none())
        }) {
            continue;
        }
        let new = s.add_marker(&m.name, m.kind, start, at.saturating_add(m.end));
        if let Some(x) = s.markers.iter_mut().find(|x| x.id == new) {
            x.comments = m.comments;
            x.color = m.color;
            x.ruler = ruler;
        }
        added += 1;
    }
    Ok(json!({"added": added}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, SourceId, TrackKind};

    #[test]
    fn merge_automation_keeps_interleaved_points_and_all_audio_and_midi_clips() {
        let mut s = Session::default();
        s.edit.edit_mode = EditMode::Shuffle;
        let audio_source = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio source"));
        let midi_source = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("MIDI source"));
        let audio_dest = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio destination"));
        let midi_dest = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("MIDI destination"));
        for (track, start) in [(audio_source, 0), (audio_dest, 100)] {
            let clip = Clip::audio(s.new_clip_id(), "Audio", SourceId(1), 0, start, 100);
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        for (track, start) in [(midi_source, 0), (midi_dest, 100)] {
            let clip = Clip::midi(s.new_clip_id(), "MIDI", start, 100, soundcraft_midi::Sequence::default());
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        for (track, param, points) in [
            (audio_source, AutoParam::Volume, [(20, -3.0), (60, -9.0), (80, -4.0)]),
            (midi_source, AutoParam::Pan(0), [(25, -0.5), (50, 0.4), (60, 0.1)]),
            (audio_dest, AutoParam::Volume, [(110, -11.0), (140, -12.0), (160, -13.0)]),
            (midi_dest, AutoParam::Pan(0), [(110, -0.1), (140, -0.2), (160, -0.3)]),
        ] {
            let lane = s.track_mut(track).unwrap().lane_mut(&param);
            for (at, value) in points {
                lane.set_point(at, value);
            }
        }
        let mut e = Engine::new(s);
        e.execute("edit.copy", &json!({"tracks": [audio_source.0, midi_source.0], "start": 0, "end": 100})).unwrap();
        assert_eq!(e.clipboard.tracks.iter().flatten().count(), 2);
        let clips: Vec<_> = e.session().tracks.iter().map(|track| track.clips().to_vec()).collect();
        let old_audio = e.session().track(audio_dest).unwrap().automation.clone();
        let old_midi = e.session().track(midi_dest).unwrap().automation.clone();

        let written = e.execute("edit.paste_merge_automation", &json!({"tracks": [audio_dest.0, midi_dest.0], "at": 100})).unwrap();
        assert_eq!(written["points"], 6);
        let points = |track, param| {
            e.session().track(track).unwrap().lane(&param).unwrap().points.iter().map(|point| (point.at, point.value)).collect::<Vec<_>>()
        };
        assert_eq!(points(audio_dest, AutoParam::Volume), [(110, -11.0), (120, -3.0), (140, -12.0), (160, -9.0), (180, -4.0)]);
        assert_eq!(points(midi_dest, AutoParam::Pan(0)), [(110, -0.1), (125, -0.5), (140, -0.2), (150, 0.4), (160, 0.1)]);
        assert!(e.session().tracks.iter().zip(&clips).all(|(track, old)| track.clips() == old.as_slice()));
        assert!(e.undo());
        assert_eq!(e.session().track(audio_dest).unwrap().automation, old_audio);
        assert_eq!(e.session().track(midi_dest).unwrap().automation, old_midi);
    }

    #[test]
    fn merge_markers_pastes_copied_markers_once() {
        let mut e = crate::demo::demo_engine();
        let first = e.session().markers.first().cloned().expect("demo has markers");
        let r = json!({"start": first.start.saturating_sub(10).max(0), "end": first.start + 10});
        e.execute("edit.select", &json!({"tracks": ["Kick"], "start": r["start"], "end": r["end"]})).unwrap();
        e.execute("edit.copy", &json!({})).unwrap();
        let before = e.session().markers.len();
        let at = 5_000_000;
        let out = e.execute("edit.paste_merge_markers", &json!({"at": at})).unwrap();
        assert_eq!(out["added"], 1);
        assert_eq!(e.session().markers.len(), before + 1);
        assert!(e.session().markers.iter().any(|m| m.name == first.name && m.start == at + first.start - r["start"].as_i64().unwrap()));
        // Pasting again at the same place adds nothing.
        assert_eq!(e.execute("edit.paste_merge_markers", &json!({"at": at})).unwrap()["added"], 0);
    }

    fn session_with_clips(starts: &[(Samples, Samples)]) -> (Engine, soundcraft_model::TrackId, Vec<ClipId>) {
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let mut ids = Vec::new();
        for (st, len) in starts {
            let id = s.new_clip_id();
            ops::place_clip(&mut s, t, Clip::audio(id, "c", SourceId(1), 0, *st, *len));
            ids.push(id);
        }
        s.edit.selected_tracks = vec![t];
        (Engine::new(s), t, ids)
    }

    fn starts(e: &Engine, t: soundcraft_model::TrackId) -> Vec<Samples> {
        e.session().track(t).map(|tr| tr.clips().iter().map(|c| c.start).collect()).unwrap_or_default()
    }

    #[test]
    fn space_clips_butts_with_gap() {
        let (mut e, t, ids) = session_with_clips(&[(0, 100), (500, 100), (2000, 50)]);
        e.execute("edit.space_clips", &json!({"clips": ids.iter().map(|c| c.0).collect::<Vec<_>>(), "gap": 10})).unwrap();
        assert_eq!(starts(&e, t), vec![0, 110, 220]);
        assert!(e.can_undo());
    }

    #[test]
    fn snap_next_and_previous() {
        let (mut e, t, ids) = session_with_clips(&[(0, 100), (300, 100), (1000, 100)]);
        e.execute("edit.snap_previous", &json!({"clip": ids[1].0})).unwrap();
        assert_eq!(starts(&e, t), vec![0, 100, 1000]);
        e.execute("edit.snap_next", &json!({"clip": ids[1].0})).unwrap();
        assert_eq!(starts(&e, t), vec![0, 900, 1000]);
    }

    #[test]
    fn cut_all_automation_can_be_pasted() {
        let (mut e, t, _) = session_with_clips(&[(0, 1000)]);
        e.execute("automation.set_point", &json!({"track": t.0, "param": "volume", "at": 100, "value": -6.0})).unwrap();
        e.execute("automation.set_point", &json!({"track": t.0, "param": "volume", "at": 400, "value": -12.0})).unwrap();
        let cut = e.execute("edit.cut_all_automation", &json!({"start": 50, "end": 250})).unwrap();
        assert!(cut["lanes"].as_u64().unwrap() >= 1, "{cut}");
        assert!(e.clipboard.automation.iter().any(|lanes| !lanes.is_empty()));
        let lane = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap().clone();
        assert!(lane.points.iter().all(|p| p.at != 100), "the cut point is gone: {:?}", lane.points);
        e.execute("edit.paste_to_current_automation", &json!({"at": 1000})).unwrap();
        let vol = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap().clone();
        assert!(vol.points.iter().any(|p| p.at >= 1000 && (p.value + 6.0).abs() < 1e-2), "paste wrote nothing at -6 dB: {:?}", vol.points);
    }

    #[test]
    fn snap_selected_neighbours_keeps_both_clips() {
        let (mut e, t, ids) = session_with_clips(&[(0, 100), (300, 100), (1000, 100)]);
        e.execute("edit.snap_next", &json!({"clips": [ids[0].0, ids[1].0]})).unwrap();
        assert_eq!(e.session().track(t).unwrap().clips().len(), 3);
        assert_eq!(starts(&e, t), vec![800, 900, 1000]);

        let (mut e, t, ids) = session_with_clips(&[(0, 100), (300, 100), (1000, 100)]);
        e.execute("edit.snap_previous", &json!({"clips": [ids[0].0, ids[1].0]})).unwrap();
        assert_eq!(e.session().track(t).unwrap().clips().len(), 3);
        assert_eq!(starts(&e, t), vec![0, 100, 1000]);
    }

    #[test]
    fn copy_and_paste_automation_only() {
        let (mut e, t, _) = session_with_clips(&[(0, 1000)]);
        e.execute("automation.set_point", &json!({"track": t.0, "param": "pan", "at": 100, "value": -1.0})).unwrap();
        e.execute("automation.set_point", &json!({"track": t.0, "param": "pan", "at": 200, "value": 1.0})).unwrap();
        e.execute("automation.set_point", &json!({"track": t.0, "param": "volume", "at": 150, "value": -6.0})).unwrap();
        e.execute("edit.cut_pan_automation", &json!({"start": 50, "end": 250})).unwrap();
        assert_eq!(e.clipboard.automation[0].len(), 1, "only the pan lane is cut");
        assert!(e.session().track(t).unwrap().lane(&AutoParam::Pan(0)).unwrap().points.is_empty());
        assert_eq!(e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap().points.len(), 1);
        // Paste pan into the volume lane, rescaled from -1..1 to -144..12.
        e.execute("track.view", &json!({"view": "volume"})).unwrap();
        e.execute("edit.paste_to_current_automation", &json!({"at": 1000})).unwrap();
        let vol = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap().clone();
        assert!((vol.value_at(1150, 0.0) - 12.0).abs() < 1e-3, "{:?}", vol.points);
        assert!((vol.value_at(1050, 0.0) + 144.0).abs() < 1e-3);
    }

    #[test]
    fn automation_type_paste_matches_the_exact_control_family_matrix() {
        let controls = [
            ("volume", -27.0),
            ("send_a_level", -27.0),
            ("pan", 0.5),
            ("pan2", 0.5),
            ("send_b_pan", 0.5),
            ("mute", 1.0),
            ("send_a_mute", 1.0),
            ("plugin:a:Drive", 2.0),
            ("plugin:b:Drive", 2.0),
        ];
        let expected = ["111110000", "111110000", "111110000", "111110000", "111110000", "000001100", "000001100", "000000011", "000000011"];
        let mut observed = Vec::new();
        for (source_id, value) in controls {
            let mut row = String::new();
            for (target_id, expected_value) in controls {
                let mut s = Session::default();
                let t = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Target"));
                let track = s.track_mut(t).unwrap();
                track.view = target_id.into();
                let target = AutoParam::parse(target_id).unwrap();
                let lane = track.lane_mut(&target);
                for at in [99, 150, 301] {
                    lane.set_point(at, target.range().2);
                }
                let original = lane.clone();
                let mut e = Engine::new(s);
                let mut source = AutomationLane::new(AutoParam::parse(source_id).unwrap());
                source.set_point(10, value);
                e.clipboard = Clipboard { length: 100, automation: vec![vec![source, AutomationLane::new(AutoParam::Mute)]], ..Clipboard::default() };
                let before = e.session_arc();
                let revision = e.revision;
                match e.execute("edit.paste_to_current_automation", &json!({"track": t.0, "at": 120})) {
                    Ok(result) => {
                        row.push('1');
                        assert_eq!(result["points"], 1);
                        let lane = e.session().track(t).unwrap().lane(&target).unwrap();
                        assert_eq!(
                            lane.points.iter().map(|point| (point.at, point.value)).collect::<Vec<_>>(),
                            [(99, original.points[0].value), (130, expected_value), (301, original.points[2].value)],
                            "{source_id} to {target_id}"
                        );
                    }
                    Err(error) => {
                        row.push('0');
                        assert!(error.to_string().contains("incompatible"), "{source_id} to {target_id}: {error}");
                        assert!(std::sync::Arc::ptr_eq(&before, &e.session_arc()));
                        assert_eq!(e.revision, revision);
                        assert!(!e.can_undo());
                    }
                }
            }
            observed.push(row);
        }
        assert_eq!(observed, expected.map(str::to_owned));
    }

    #[test]
    fn automation_type_paste_rejects_any_later_ambiguous_or_incompatible_row_before_editing() {
        let mut s = Session::default();
        let first = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("First destination"));
        let second = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Second destination"));
        for (t, view) in [(first, "pan2"), (second, "mute")] {
            let track = s.track_mut(t).unwrap();
            track.view = view.into();
            track.lane_mut(&AutoParam::parse(view).unwrap()).set_point(200, 0.0);
        }
        let mut e = Engine::new(s);
        let copied_pan = |which| {
            let mut lane = AutomationLane::new(AutoParam::Pan(which));
            lane.set_point(20, 0.5);
            lane
        };
        for (second_row, error) in [(vec![copied_pan(0), copied_pan(1)], "multiple copied"), (vec![copied_pan(0)], "incompatible")] {
            e.clipboard = Clipboard {
                length: 100,
                automation: vec![vec![copied_pan(0), AutomationLane::new(AutoParam::Mute)], second_row],
                ..Clipboard::default()
            };
            let before = e.session_arc();
            let clipboard = e.clipboard.clone();
            let revision = e.revision;
            let err = e.execute("edit.paste_to_current_automation", &json!({"tracks": [first.0, second.0], "at": 180})).unwrap_err();
            assert!(err.to_string().contains(error), "{err}");
            assert!(err.to_string().contains("Second destination"), "{err}");
            assert!(std::sync::Arc::ptr_eq(&before, &e.session_arc()));
            assert_eq!(e.revision, revision);
            assert_eq!(e.clipboard, clipboard);
            assert!(!e.can_undo());
        }
    }

    #[test]
    fn clip_gain_copy_paste() {
        let (mut e, t, ids) = session_with_clips(&[(0, 1000), (2000, 1000)]);
        e.execute("clip.gain", &json!({"clip": ids[0].0, "db": -6.0})).unwrap();
        e.execute("edit.copy_clip_gain", &json!({"start": 0, "end": 1000})).unwrap();
        e.execute("edit.paste_clip_gain", &json!({"at": 2000})).unwrap();
        let c = e.session().track(t).unwrap().clips()[1].clone();
        assert!((clip_db(&c, 500) + 6.0).abs() < 1e-3, "{c:?}");
    }

    #[test]
    fn clear_clip_gain_only_flattens_the_intersecting_audio_samples() {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let spare = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let source = crate::io::add_source(
            &mut session,
            "Generated solid sample",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 256]] },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let id = session.new_clip_id();
        let start = 513;
        let length = 192;
        let clip = Clip::audio(id, "Edited", source, 9, start, length);
        let original = Clip { gain_db: -6.0, gain_env: vec![(0, -3.0), (43, -3.0), (63, 4.0), (103, 5.0), (129, 2.0), (180, 2.0)], ..clip };
        crate::edit::place_clip(&mut session, track, original.clone());
        let other_id = session.new_clip_id();
        let other = Clip { id: other_id, ..original.clone() };
        crate::edit::place_clip(&mut session, spare, other.clone());
        let mut engine = Engine::new(session);
        let render = |engine: &Engine| soundcraft_mix::render_clips(engine.session(), track, original.range());
        let before = render(&engine);
        let (left, right) = (39, 132);
        engine.execute("edit.select", &json!({"tracks": [track.0], "start": start + left, "end": start + right})).unwrap();
        assert_eq!(engine.execute("edit.clear_clip_gain", &json!({})).unwrap()["clips"], 1);
        let output = render(&engine);
        assert_eq!(output[0][..left as usize], before[0][..left as usize]);
        assert!(output[0][left as usize..right as usize].iter().all(|&sample| sample == 0.5));
        assert_eq!(output[0][right as usize..], before[0][right as usize..]);
        let (_, cleared) = engine.session().find_clip(id).unwrap();
        assert_eq!((cleared.range(), cleared.source_offset()), (original.range(), original.source_offset()));
        assert_eq!(engine.session().find_clip(other_id).unwrap().1, &other);
        assert_eq!(engine.execute("edit.clear_clip_gain", &json!({})).unwrap()["clips"], 0);
        assert!(engine.undo());
        assert_eq!(engine.session().find_clip(id).unwrap().1, &original);
    }

    #[test]
    fn cut_clip_gain_can_be_pasted() {
        let (mut e, t, ids) = session_with_clips(&[(0, 1000), (2000, 1000), (4000, 1000)]);
        e.execute("clip.gain", &json!({"clip": ids[0].0, "db": -6.0})).unwrap();
        e.execute("clip.gain", &json!({"clip": ids[2].0, "db": -12.0})).unwrap();
        // An older copy sits in the clipboard: the paste must get the cut gain, not this one.
        e.execute("edit.copy_clip_gain", &json!({"start": 4000, "end": 5000})).unwrap();
        e.execute("edit.select", &json!({"tracks": [t.0], "clips": [ids[0].0], "start": 0, "end": 1000})).unwrap();
        e.execute("edit.cut_clip_gain", &json!({})).unwrap();
        let src = e.session().track(t).unwrap().clips()[0].clone();
        assert!(clip_db(&src, 500).abs() < 1e-3, "cut resets the source: {src:?}");
        e.execute("edit.paste_clip_gain", &json!({"at": 2000})).unwrap();
        let c = e.session().track(t).unwrap().clips()[1].clone();
        assert!((clip_db(&c, 500) + 6.0).abs() < 1e-3, "{c:?}");
    }

    #[test]
    fn move_to_new_playlist_clears_main() {
        let (mut e, t, _) = session_with_clips(&[(0, 1000)]);
        e.execute("edit.move_to_new_playlist", &json!({"start": 200, "end": 400})).unwrap();
        let tr = e.session().track(t).unwrap();
        assert_eq!(tr.playlists.len(), 2);
        assert_eq!(tr.active_playlist, 0);
        assert_eq!(tr.playlists[1].clips.len(), 1);
        assert_eq!(tr.playlists[1].clips[0].range(), Range::new(200, 400));
        assert!(tr.clips().iter().all(|c| !c.range().overlaps(&Range::new(200, 400))));
        // Target playlist needs a designation first.
        assert!(e.execute("edit.copy_to_target_playlist", &json!({"start": 0, "end": 100})).is_err());
        e.execute("track.playlist_select", &json!({"index": 1})).unwrap();
        e.execute("track.designate_target_playlist", &json!({})).unwrap();
        e.execute("track.playlist_select", &json!({"index": 0})).unwrap();
        e.execute("edit.copy_to_target_playlist", &json!({"start": 0, "end": 100})).unwrap();
        assert_eq!(e.session().track(t).unwrap().playlists[1].clips.len(), 2);
    }

    #[test]
    fn coalesce_volume_into_clip_gain_and_back() {
        let (mut e, t, _) = session_with_clips(&[(0, 1000)]);
        e.execute("automation.set_point", &json!({"track": t.0, "at": 0, "value": -10.0})).unwrap();
        e.execute("automation.set_point", &json!({"track": t.0, "at": 1000, "value": 0.0})).unwrap();
        e.execute("edit.automation_coalesce_volume_to_clip_gain", &json!({})).unwrap();
        let c = e.session().track(t).unwrap().clips()[0].clone();
        assert!((clip_db(&c, 500) + 5.0).abs() < 1e-3);
        assert!(e.session().track(t).unwrap().lane(&AutoParam::Volume).is_none());
        e.execute("edit.automation_coalesce_clip_gain_to_volume", &json!({})).unwrap();
        let tr = e.session().track(t).unwrap();
        assert!((tr.lane(&AutoParam::Volume).unwrap().value_at(500, 0.0) + 5.0).abs() < 0.1);
        assert_eq!(tr.clips()[0].gain_db, 0.0);
    }

    #[test]
    fn glide_and_trim() {
        let (mut e, t, _) = session_with_clips(&[(0, 1000)]);
        e.execute("automation.set_point", &json!({"track": t.0, "at": 0, "value": -10.0})).unwrap();
        e.execute("mix.volume", &json!({"db": 0.0})).unwrap();
        e.execute("edit.automation_glide_to_all", &json!({"start": 100, "end": 300})).unwrap();
        let l = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap().clone();
        assert!((l.value_at(200, 0.0) + 5.0).abs() < 0.1);
        assert!((l.value_at(600, 0.0) + 10.0).abs() < 1e-3, "after the glide the old curve resumes");
        e.execute("edit.automation_trim_to_all", &json!({"start": 400, "end": 500})).unwrap();
        let l = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap().clone();
        assert!((l.value_at(450, 0.0)).abs() < 1e-3);
        assert!((l.value_at(700, 0.0) + 10.0).abs() < 1e-3);
    }

    #[test]
    fn glide_hold_reaches_a_volume_target_and_leaves_later_breakpoints_exact() {
        let (mut e, track, _) = session_with_clips(&[(0, 2000)]);
        let tr = e.session_mut().track_mut(track).unwrap();
        tr.mixer.volume_db = -4.0;
        let lane = tr.lane_mut(&AutoParam::Volume);
        for (at, value) in [(0, -24.0), (1000, -12.0), (1700, -32.0)] {
            lane.set_point(at, value);
        }
        let original = lane.clone();
        let clips = tr.clips().to_vec();
        let args = json!({"track": track.0, "start": 100, "end": 300});
        e.execute("edit.automation_glide_and_hold", &args).unwrap();
        let tr = e.session().track(track).unwrap();
        let lane = tr.lane(&AutoParam::Volume).unwrap();

        assert!((lane.value_at(200, 0.0) - (original.value_at(100, 0.0) - 4.0) / 2.0).abs() < 1e-5);
        assert!((lane.value_at(300, 0.0) - (-4.0)).abs() < 1e-5);
        assert_eq!(lane.value_at(999, 0.0), -4.0);
        assert_eq!(&lane.points[lane.points.partition_point(|p| p.at < 1000)..], &original.points[1..]);
        assert_eq!(lane.value_at(1450, 0.0), original.value_at(1450, 0.0));
        assert!((lane.value_at(50, 0.0) - original.value_at(50, 0.0)).abs() < 1e-5);
        assert_eq!(tr.clips(), clips.as_slice());

        assert!(e.undo());
        assert_eq!(e.session().track(track).unwrap().lane(&AutoParam::Volume), Some(&original));
        e.execute("edit.automation_glide_to_all", &args).unwrap();
        let lane = e.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();
        assert_eq!(lane.value_at(301, 0.0), original.value_at(300, 0.0));
    }

    #[test]
    fn glide_hold_preserves_separate_endpoints_on_segmented_pan_lanes() {
        for next_right in [Some(301), None] {
            let mut s = Session::default();
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
            let tr = s.track_mut(track).unwrap();
            tr.mixer.pan = vec![0.5, -0.5];
            let left = tr.lane_mut(&AutoParam::Pan(0));
            for (at, value) in [(25, -0.75), (150, -0.5), (225, 0.125), (525, -0.5), (750, 0.25)] {
                left.set_point(at, value);
            }
            let original_left = left.clone();
            let right = tr.lane_mut(&AutoParam::Pan(1));
            for (at, value) in [(20, 0.25), (190, 0.5), (275, 0.75)] {
                right.set_point(at, value);
            }
            if let Some(at) = next_right {
                right.set_point(at, 0.375);
                right.set_point(425, 0.125);
            }
            let original_right = right.clone();
            tr.lane_mut(&AutoParam::Volume).set_point(200, -18.0);
            let untouched = tr.lane(&AutoParam::Volume).unwrap().clone();
            let mut e = Engine::new(s);
            e.execute("edit.automation_glide_pan", &json!({"track": track.0, "start": 100, "end": 300, "hold_to_next": true})).unwrap();

            let tr = e.session().track(track).unwrap();
            let left = tr.lane(&AutoParam::Pan(0)).unwrap();
            let right = tr.lane(&AutoParam::Pan(1)).unwrap();
            assert!(!left.points.iter().any(|pt| pt.at == 150 || pt.at == 225));
            assert_eq!(left.value_at(524, 0.0), 0.5);
            assert_eq!(&left.points[left.points.partition_point(|p| p.at < 525)..], &original_left.points[3..]);
            assert_eq!(left.value_at(600, 0.0), original_left.value_at(600, 0.0));
            assert_eq!(right.value_at(300, 0.0), -0.5);
            if next_right.is_some() {
                assert_eq!(&right.points[right.points.partition_point(|p| p.at < 301)..], &original_right.points[3..]);
                assert_eq!(right.value_at(301, 0.0), 0.375);
            } else {
                assert_eq!(right.value_at(800, 0.0), -0.5);
            }
            assert_eq!(tr.lane(&AutoParam::Volume), Some(&untouched));
        }
    }

    #[test]
    fn merge_midi_keeps_existing_notes() {
        let mut e = crate::demo::demo_engine();
        let keys = e.session().track_by_name("Keys").unwrap().id;
        let clip = e.session().track(keys).unwrap().clips()[0].clone();
        let before = match &clip.content {
            ClipContent::Midi { sequence } => sequence.notes.len(),
            _ => 0,
        };
        let r = Range::new(clip.start, clip.start + 48_000);
        e.execute("edit.select", &json!({"tracks": [keys.0], "start": r.start, "end": r.end})).unwrap();
        e.execute("edit.copy", &json!({})).unwrap();
        let copied = match &e.clipboard.tracks[0][0].content {
            ClipContent::Midi { sequence } => sequence.notes_in(0, e.clipboard.midi_tick_lengths[&clip.id]).count(),
            _ => 0,
        };
        e.execute("edit.paste_merge_midi", &json!({"at": clip.start + 96_000})).unwrap();
        let after = match &e.session().track(keys).unwrap().clips()[0].content {
            ClipContent::Midi { sequence } => sequence.notes.len(),
            _ => 0,
        };
        assert_eq!(after, before + copied);
    }

    #[test]
    fn tce_uses_one_edit_to_timeline_ratio_for_staggered_clips_on_two_tracks() {
        use soundcraft_model::FileFormat;

        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let mut tracks = Vec::new();
        let mut clips = Vec::new();
        let mut sources = Vec::new();
        for (name, start, length, frequency) in [("Outgoing", 2_000, 4_000, 240.0), ("Incoming", 7_000, 3_000, 360.0)] {
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            let channels = vec![(0..8_000).map(|i| (i as f32 * frequency * std::f32::consts::TAU / rate as f32).sin() * 0.4).collect()];
            let source = crate::io::add_source(&mut s, name, craft_audio::AudioBuffer { sample_rate: rate, channels }, None, FileFormat::Wav);
            let clip = s.new_clip_id();
            ops::place_clip(&mut s, track, Clip::audio(clip, name, source, 1_000, start, length));
            tracks.push(track);
            clips.push(clip);
            sources.push(source);
        }
        // Neither leading nor trailing silence belongs to the clips; both belong to the edit range.
        s.edit.link_timeline_edit = false;
        s.edit.selected_tracks = tracks.clone();
        s.edit.selection = Range::new(1_000, 11_000);
        s.edit.timeline_selection = Range::new(20_000, 35_000);
        let mut e = Engine::new(s);
        let before = e.session_arc();
        let undo = e.undo_history().len();
        let fitted = e.execute("edit.tce_to_timeline", &json!({})).unwrap();
        assert_eq!(fitted["ratio"], 1.5);
        assert_eq!(fitted["clips"], json!(clips));
        let after = e.session();
        let fitted_ranges: Vec<_> = clips.iter().map(|&id| after.find_clip(id).unwrap().1.range()).collect();
        assert_eq!(fitted_ranges, [Range::new(21_500, 27_500), Range::new(29_000, 33_500)]);
        assert_eq!(after.edit.selected_tracks, tracks);
        assert_eq!(after.edit.selection, before.edit.timeline_selection);
        assert_eq!(after.edit.timeline_selection, before.edit.timeline_selection);
        for ((id, source), length) in clips.into_iter().zip(sources).zip([6_000, 4_500]) {
            let clip = after.find_clip(id).unwrap().1;
            let rendered = clip.source().unwrap();
            assert_ne!(rendered, source);
            assert_eq!(clip.source_offset(), 0);
            assert_eq!(after.source(rendered).unwrap().frames, length);
            assert!(after.pool.get(rendered).unwrap().buffer.channels[0].iter().any(|sample| sample.abs() > 0.1));
            assert!(std::sync::Arc::ptr_eq(after.pool.get(source).unwrap(), before.pool.get(source).unwrap()));
        }
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());

        e.execute("edit.select", &json!({"start": 2_500, "end": 11_000})).unwrap();
        let partial = e.session_arc();
        assert!(e.execute("edit.tce_to_timeline", &json!({})).is_err());
        assert_eq!(e.session(), partial.as_ref());
    }

    #[test]
    fn tce_fits_timeline() {
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let tone: Vec<f32> = (0..24_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let buf = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![tone] };
        let src = crate::io::add_source(&mut s, "tone", buf, None, soundcraft_model::FileFormat::Wav);
        let id = s.new_clip_id();
        ops::place_clip(&mut s, t, Clip::audio(id, "tone", src, 0, 0, 24_000));
        s.edit.selected_tracks = vec![t];
        s.edit.selected_clips = vec![id];
        s.edit.timeline_selection = Range::new(1000, 31_000);
        let mut e = Engine::new(s);
        let r = e.execute("edit.tce_to_timeline", &json!({})).unwrap();
        assert!((r["ratio"].as_f64().unwrap() - 1.25).abs() < 1e-9);
        let nc = e.session().find_clip(id).unwrap().1.clone();
        assert_eq!((nc.start, nc.length), (1000, 30_000));
        let nsrc = nc.source().unwrap();
        assert_ne!(nsrc, src);
        assert_eq!(e.session().source(nsrc).unwrap().frames, 30_000);
        assert!(e.session().pool.get(nsrc).unwrap().buffer.channels[0].iter().any(|v| v.abs() > 0.1));
    }

    #[test]
    fn extend_to_members() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 2})).unwrap();
        e.execute("track.move_to_new_folder", &json!({})).unwrap();
        let folder = e.session().tracks.iter().find(|t| t.is_folder()).unwrap().id;
        e.execute("edit.select", &json!({"tracks": [folder.0]})).unwrap();
        e.execute("edit.extend_down_to_members", &json!({})).unwrap();
        assert_eq!(e.session().edit.selected_tracks.len(), 3);
        let member = e.session().tracks.iter().find(|t| t.folder == Some(folder)).unwrap().id;
        e.execute("edit.select", &json!({"tracks": [member.0]})).unwrap();
        e.execute("edit.extend_up_to_members", &json!({})).unwrap();
        assert_eq!(e.session().edit.selected_tracks.len(), 3);
    }

    #[test]
    fn marker_lane_selection() {
        let mut e = Engine::default();
        e.execute("edit.marker_lane_move_down", &json!({})).unwrap();
        e.execute("edit.marker_lane_extend_down", &json!({})).unwrap();
        let r = e.execute("edit.marker_lane_extend_up", &json!({})).unwrap();
        assert_eq!(r["lanes"], json!([1, 3]));
        let r = e.execute("edit.marker_lane_move_up", &json!({})).unwrap();
        assert_eq!(r["lanes"], json!([1, 1]));
    }

    #[test]
    fn duplicate_and_extend() {
        let (mut e, t, _) = session_with_clips(&[(0, 100)]);
        e.execute("edit.duplicate_extend", &json!({"start": 0, "end": 100})).unwrap();
        assert_eq!(starts(&e, t), vec![0, 100]);
        assert_eq!(e.session().edit.selection, Range::new(0, 200));
    }
}
