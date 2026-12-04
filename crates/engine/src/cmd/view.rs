//! View menu commands that change saved view state (zoom, rulers, counters, grid/nudge).
use super::{CommandSpec, always, bad, bool_or, f32_or, f64_or, i64_or, position_param, str_param, track_param, tracks_required};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{
    MUSICAL_TIMELINE, Session, TimelineAxis, TimelineScale, TrackKind, reset_track_waveform_scales, set_track_waveform_scale, track_waveform_scale,
};
use soundcraft_time::{FeetFramesValue, FrameRate, GridScale, GridValue, MAX_POSITION, NoteValue, Samples, TimeFormat, Timecode, TimecodeValue};

const SECONDARY_TIMECODE: &str = "view.secondary_timecode.";

pub fn secondary_timecode_rate(session: &Session) -> Option<FrameRate> {
    let rate = session.edit.flags.range(SECONDARY_TIMECODE.to_owned()..).next()?.strip_prefix(SECONDARY_TIMECODE)?;
    FrameRate::ALL.into_iter().find(|r| r.label() == rate)
}

/// Timecode at the given rate, with the same sample-based session origin as the primary counter.
pub fn timecode_at_rate(session: &Session, at: Samples, rate: FrameRate) -> String {
    let absolute = at.saturating_add(session.timecode_start);
    Timecode::from_samples(absolute, rate, session.sample_rate).format(rate)
}

fn configure_secondary_timecode(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "view.secondary_timecode";
    let at = position_param(e, ID, p, "at")?.unwrap_or(e.session().edit.selection.start);
    if let Some(value) = p.get("rate") {
        let rate = if value.is_null() {
            None
        } else {
            let label = value.as_str().ok_or_else(|| bad(ID, "choose a timecode rate label or null"))?;
            Some(FrameRate::ALL.into_iter().find(|r| r.label().eq_ignore_ascii_case(label)).ok_or_else(|| bad(ID, "unknown timecode rate"))?)
        };
        if rate != secondary_timecode_rate(e.session()) {
            let s = e.session_mut();
            s.edit.flags.retain(|flag| !flag.starts_with(SECONDARY_TIMECODE));
            if let Some(rate) = rate {
                s.edit.set_flag(&format!("{SECONDARY_TIMECODE}{}", rate.label()), true);
            }
        }
    }
    let s = e.session();
    let readout = |rate: FrameRate| json!({"rate":rate.label(),"text":timecode_at_rate(s,at,rate)});
    Ok(json!({"at":at,"primary":readout(s.frame_rate),"secondary":secondary_timecode_rate(s).map(readout)}))
}

/// Returns commands that control saved view, counter, Grid, and Nudge state.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "view.timeline_scale", "Timeline Spacing", [], None, "{scale: samples|musical}", always, |e, p| {
            let scale = str_param(p, "scale").and_then(TimelineScale::from_id).ok_or_else(|| bad("view.timeline_scale", "choose samples or musical spacing"))?;
            if TimelineScale::for_session(e.session()) != scale {
                e.session_mut().edit.set_flag(MUSICAL_TIMELINE, scale == TimelineScale::Musical);
            }
            Ok(json!({"scale": scale.id()}))
        }),
        cmd!(noundo "view.secondary_timecode", "Secondary Timecode", [], None,
            "{rate?: timecode rate label or null (off), at?: timeline position (defaults to the Edit selection)} — reads both clocks at the same sample",
            always, configure_secondary_timecode),
        cmd!(view "view.zoom_in", "Zoom In", [], Some("Cmd+]"), "{}", always, |e, _| zoom(e, 0.5, None)),
        cmd!(view "view.zoom_out", "Zoom Out", [], Some("Cmd+["), "{}", always, |e, _| zoom(e, 2.0, None)),
        cmd!(view "view.zoom_by", "Zoom By", [], None, "{factor: >1 zooms in, x?: px into the timeline to hold (else the insertion point if on screen)}", always, |e, p| {
            let f = p.get("factor").and_then(Value::as_f64).filter(|f| *f > 0.0).ok_or_else(|| bad("view.zoom_by", "factor must be a positive number"))?;
            zoom(e, 1.0 / f, p.get("x").and_then(Value::as_f64))
        }),
        cmd!(view "view.zoom_set", "Set Zoom", [], None, "{samples_per_px, anchor?, x?: px into the timeline}", always, zoom_set),
        cmd!(view "view.zoom_to_range", "Zoom to Time Range", [], None, "{start, end, width_px?: 1200}", always, |e, p| {
            let cmd = "view.zoom_to_range";
            let start = position_param(e, cmd, p, "start")?.ok_or_else(|| bad(cmd, "start is required"))?.max(0);
            let end = position_param(e, cmd, p, "end")?.ok_or_else(|| bad(cmd, "end is required"))?.max(0);
            let range = soundcraft_time::Range::new(start, end);
            if range.is_empty() {
                return Err(bad(cmd, "the time range must have a duration"));
            }
            let w = f64_or(p, "width_px", 1200.0).max(1.0);
            let axis = TimelineAxis::new(e.session());
            let span = axis.project(range.end) - axis.project(range.start);
            let z = e.zoom_mut();
            z.samples_per_px = (span / w).clamp(MIN_SPP, MAX_SPP);
            z.scroll = range.start;
            Ok(json!({"samples_per_px": z.samples_per_px, "scroll": z.scroll}))
        }),
        cmd!(view "view.zoom_preset", "Zoom Preset", [], Some("Cmd+Ctrl+1-5"), "{preset: 1..5, store?: bool}", always, |e, p| {
            let i = (i64_or(p, "preset", 1).clamp(1, 5) - 1) as usize;
            let z = e.zoom_mut();
            if bool_or(p, "store", false) {
                if let Some(slot) = z.presets.get_mut(i) { *slot = z.samples_per_px }
            } else if let Some(v) = z.presets.get(i) {
                z.samples_per_px = v.clamp(MIN_SPP, MAX_SPP);
            }
            Ok(json!({"samples_per_px": z.samples_per_px}))
        }),
        cmd!(view "view.zoom_to_selection", "Zoom to Selection", [], Some("Alt+F"), "{width_px?: 1200}", always, |e, p| {
            let w = f64_or(p, "width_px", 1200.0).max(100.0);
            let s = e.session();
            let r = s.edit.selection;
            if !r.is_empty() {
                let axis = TimelineAxis::new(s);
                let span = axis.project(r.end) - axis.project(r.start);
                let z = e.zoom_mut();
                z.samples_per_px = (span / w).clamp(MIN_SPP, MAX_SPP);
                z.scroll = r.start;
            }
            Ok(json!({}))
        }),
        cmd!(view "view.zoom_fit", "Fit Session Horizontally", ["View"], Some("Ctrl+Alt+A"), "{width_px?: 1200, min_duration_seconds?: 30}", always, |e, p| zoom_fit(e, p, false)),
        cmd!(view "view.zoom_fit_all", "Fit Session and Reset Scales", ["View"], Some("Alt+A"), "{width_px?: 1200, min_duration_seconds?: 30}", always, |e, p| zoom_fit(e, p, true)),
        cmd!(view "view.scroll", "Scroll Timeline", [], None, "{to?: position, by_px?: n}", always, |e, p| {
            let to = position_param(e, "view.scroll", p, "to")?;
            let by = f64_or(p, "by_px", 0.0);
            let s = e.session();
            let z = s.edit.zoom;
            let axis = TimelineAxis::new(s);
            let scroll = to.unwrap_or_else(|| {
                if TimelineScale::for_session(s) == TimelineScale::Samples {
                    z.scroll.saturating_add(soundcraft_time::to_samples(by * z.samples_per_px))
                } else {
                    axis.unproject(axis.project(z.scroll) + by * z.samples_per_px)
                }
            }).clamp(0, MAX_POSITION);
            e.zoom_mut().scroll = scroll;
            Ok(json!({"scroll": scroll}))
        }),
        cmd!(view "view.waveform_zoom", "Waveform Zoom", [], Some("Cmd+Alt+[ / ]"), "{factor?: 2 | value}", always, |e, p| {
            let z = e.zoom_mut();
            let w = if let Some(v) = p.get("value").and_then(Value::as_f64) { v as f32 } else { z.waveform_zoom * f32_or(p, "factor", 2.0) };
            z.waveform_zoom = if w.is_finite() { w.clamp(0.25, 64.0) } else { 1.0 };
            Ok(json!({"waveform_zoom": z.waveform_zoom}))
        }),
        cmd!(noundo "view.waveform_track_zoom", "Increase Selected Track Scale", ["View", "Waveforms"], None, "{track?, tracks?, factor?: 2, value?: relative scale}", audio_selected, |e, p| scale_track_waveforms(e, p, 2.0)),
        cmd!(noundo "view.waveform_track_zoom_out", "Decrease Selected Track Scale", ["View", "Waveforms"], None, "{track?, tracks?}", audio_selected, |e, p| scale_track_waveforms(e, p, 0.5)),
        cmd!(noundo "view.waveform_match", "Match to Top Audio Track", ["View", "Waveforms"], None, "{track?: reference track (default first shown audio track)}", audio_shown, match_waveform_scales),
        cmd!(noundo "view.ruler", "Rulers", ["View", "Rulers"], None, "{ruler: bars_beats|min_secs|timecode|feet_frames|samples|tempo|meter|markers|key|chords, visible?: bool}", always, ruler),
        cmd!(noundo "view.main_counter", "Main Counter", ["View", "Main Counter"], None, "{format: bars_beats|min_secs|timecode|feet_frames|samples}", always, |e, p| {
            let f = str_param(p, "format").and_then(TimeFormat::from_id).ok_or_else(|| bad("view.main_counter", "unknown format"))?;
            let edit = &mut e.session_mut().edit;
            edit.main_counter = f;
            let scale = grid_scale(f);
            if edit.grid_follow_main && edit.grid.scale() != scale {
                edit.grid = GridValue::for_scale(scale);
            }
            if edit.grid_follow_main {
                edit.grid_clips_markers = false;
            }
            if edit.nudge_follow_main && edit.nudge.scale() != scale {
                edit.nudge = GridValue::for_scale(scale);
            }
            Ok(json!({"format": f}))
        }),
        cmd!(noundo "view.sub_counter", "Sub Counter", [], None, "{format?: … | null}", always, |e, p| {
            let f = str_param(p, "format").and_then(TimeFormat::from_id);
            e.session_mut().edit.sub_counter = f;
            Ok(json!({"format": f}))
        }),
        cmd!(noundo "view.grid", "Grid Value", [], Some("Shift+=/-"), "{value?, step?, format?: bars_beats|min_secs|timecode|feet_frames|samples|clips_markers, follow_main?: bool, lines?: bool}", always, |e, p| {
            let current = e.session().edit.grid;
            let requested_scale = str_param(p, "format").and_then(GridScale::from_id);
            let mut g = requested_grid_value(p, current).ok_or_else(|| bad("view.grid", "unknown grid value or format"))?;
            let lines = p.get("lines").and_then(Value::as_bool);
            let follow = p.get("follow_main").and_then(Value::as_bool);
            if follow == Some(true) {
                let scale = grid_scale(e.session().edit.main_counter);
                if g.scale() != scale {
                    g = GridValue::for_scale(scale);
                }
            }
            let s = e.session_mut();
            s.edit.grid = g;
            if p.get("value").is_some() || p.get("step").is_some() {
                s.edit.grid_clips_markers = false;
            }
            if let Some(scale) = requested_scale {
                s.edit.grid_clips_markers = scale == GridScale::ClipsMarkers;
            }
            if follow == Some(true) {
                s.edit.grid_clips_markers = false;
            }
            s.edit.grid_follow_main = follow.unwrap_or(
                s.edit.grid_follow_main && !s.edit.grid_clips_markers && g.scale() == grid_scale(s.edit.main_counter),
            );
            if let Some(l) = lines { s.edit.grid_lines = l }
            let format = if s.edit.grid_clips_markers { GridScale::ClipsMarkers } else { g.scale() };
            Ok(json!({"grid": g.label(), "format": format.id(), "follow_main": s.edit.grid_follow_main}))
        }),
        cmd!(noundo "view.grid_lines", "Show Grid Lines", [], None, "{value?: bool}", always, |e, p| {
            let s = e.session_mut();
            s.edit.grid_lines = p.get("value").and_then(Value::as_bool).unwrap_or(!s.edit.grid_lines);
            Ok(json!({"value": s.edit.grid_lines}))
        }),
        cmd!(noundo "view.nudge", "Nudge Value", [], Some("Alt+Shift+=/-"), "{value?, step?, format?: bars_beats|min_secs|timecode|feet_frames|samples, follow_main?: bool}", always, |e, p| {
            let current = e.session().edit.nudge;
            if str_param(p, "format").and_then(GridScale::from_id) == Some(GridScale::ClipsMarkers) {
                return Err(bad("view.nudge", "Clips/Markers is available only for Grid"));
            }
            let mut g = requested_grid_value(p, current).ok_or_else(|| bad("view.nudge", "unknown nudge value or format"))?;
            let follow = p.get("follow_main").and_then(Value::as_bool);
            if follow == Some(true) {
                let scale = grid_scale(e.session().edit.main_counter);
                if g.scale() != scale {
                    g = GridValue::for_scale(scale);
                }
            }
            let edit = &mut e.session_mut().edit;
            edit.nudge = g;
            edit.nudge_follow_main = follow.unwrap_or(edit.nudge_follow_main && g.scale() == grid_scale(edit.main_counter));
            Ok(json!({"nudge": g.label(), "format": g.scale().id(), "follow_main": edit.nudge_follow_main}))
        }),
    ]
}

fn zoom_fit(e: &mut Engine, p: &Value, reset_waveform: bool) -> Result<Value> {
    let width = f64_or(p, "width_px", 1200.0).max(100.0);
    let minimum = f64_or(p, "min_duration_seconds", 30.0).clamp(1.0, 86_400.0);
    let s = e.session();
    let end = TimelineAxis::new(s).project(s.content_end().max(s.sample_rate.samples(minimum)));
    let zoom = e.zoom_mut();
    zoom.samples_per_px = (end * 1.05 / width).clamp(MIN_SPP, MAX_SPP);
    zoom.scroll = 0;
    if reset_waveform {
        zoom.waveform_zoom = 1.0;
        soundcraft_model::reset_track_waveform_scales(&mut e.session_mut().edit);
    }
    Ok(json!({}))
}

fn audio_selected(e: &Engine) -> std::result::Result<(), String> {
    let s = e.session();
    if s.tracks.iter().any(|t| t.kind == TrackKind::Audio && s.edit.selected_tracks.contains(&t.id)) {
        Ok(())
    } else {
        Err("select an audio track".into())
    }
}

fn audio_shown(e: &Engine) -> std::result::Result<(), String> {
    let s = e.session();
    if s.tracks.iter().any(|t| t.kind == TrackKind::Audio && s.track_shown(t)) { Ok(()) } else { Err("no audio track is shown".into()) }
}

fn scale_track_waveforms(e: &mut Engine, p: &Value, default_factor: f64) -> Result<Value> {
    let cmd = if default_factor > 1.0 { "view.waveform_track_zoom" } else { "view.waveform_track_zoom_out" };
    let tracks = tracks_required(e, cmd, p)?;
    let factor = f64_or(p, "factor", default_factor);
    let absolute = p.get("value").and_then(Value::as_f64);
    let s = e.session();
    let scales = tracks
        .into_iter()
        .filter_map(|id| s.track(id).filter(|t| t.kind == TrackKind::Audio))
        .map(|t| {
            let scale = absolute.unwrap_or_else(|| track_waveform_scale(&s.edit, t.id) * factor);
            (t.id, scale)
        })
        .collect::<Vec<_>>();
    if scales.is_empty() {
        return Err(bad(cmd, "select an audio track"));
    }
    let edit = &mut e.session_mut().edit;
    for (id, scale) in &scales {
        set_track_waveform_scale(edit, *id, *scale);
    }
    let scales = scales.into_iter().map(|(id, _)| json!({"track": id, "scale": track_waveform_scale(edit, id)})).collect::<Vec<_>>();
    Ok(json!({"tracks": scales}))
}

fn match_waveform_scales(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "view.waveform_match";
    let source = track_param(e, cmd, p, "track")?;
    let s = e.session();
    let audio = s.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
    let reference = audio.clone().find(|t| source.map_or_else(|| s.track_shown(t), |id| t.id == id));
    let Some(reference) = reference else {
        return Err(bad(cmd, "the reference must be an audio track"));
    };
    let (reference, scale) = (reference.id, track_waveform_scale(&s.edit, reference.id));
    let targets = audio.map(|t| t.id).collect::<Vec<_>>();
    let edit = &mut e.session_mut().edit;
    if scale == 1.0 {
        reset_track_waveform_scales(edit);
    } else {
        for id in &targets {
            set_track_waveform_scale(edit, *id, scale);
        }
    }
    Ok(json!({"reference": reference, "scale": scale, "tracks": targets}))
}

const MIN_SPP: f64 = 0.25;
const MAX_SPP: f64 = 1_000_000.0;
/// Pixel column an off-screen edit cursor is brought to when zooming (the engine does not know the viewport width).
const OFFSCREEN_CURSOR_PX: f64 = 500.0;

fn zoom_set(e: &mut Engine, p: &Value) -> Result<Value> {
    let spp = f64_or(p, "samples_per_px", 1024.0).clamp(MIN_SPP, MAX_SPP);
    let scroll = position_param(e, "view.zoom_set", p, "anchor")?.map(|anchor| {
        let axis = TimelineAxis::new(e.session());
        let x = f64_or(p, "x", 0.0);
        let target = axis.project(anchor) - x * spp;
        axis.unproject(target.clamp(0.0, axis.project(MAX_POSITION)))
    });
    let zoom = e.zoom_mut();
    zoom.samples_per_px = spp;
    if let Some(scroll) = scroll {
        zoom.scroll = scroll;
    }
    Ok(json!({"samples_per_px": spp}))
}

fn zoom(e: &mut Engine, f: f64, x: Option<f64>) -> Result<Value> {
    let s = e.session();
    let axis = TimelineAxis::new(s);
    let (old, scroll) = (s.edit.zoom.samples_per_px, axis.project(s.edit.zoom.scroll));
    let insertion = axis.project(s.edit.selection.start);
    let new = (old * f).clamp(MIN_SPP, MAX_SPP);
    // Without a pointer, hold the edit cursor when visible and centre it when off-screen.
    let cursor_x = (insertion - scroll) / old;
    let target = match x {
        Some(x) => scroll + x * (old - new),
        None if (0.0..4000.0).contains(&cursor_x) => scroll + cursor_x * (old - new),
        None => insertion - OFFSCREEN_CURSOR_PX * new,
    };
    let scroll = axis.unproject(target.clamp(0.0, axis.project(MAX_POSITION)));
    let z = e.zoom_mut();
    z.scroll = scroll;
    z.samples_per_px = new;
    Ok(json!({"samples_per_px": new, "scroll": scroll}))
}

fn ruler(e: &mut Engine, p: &Value) -> Result<Value> {
    const ALL: [&str; 10] = ["bars_beats", "min_secs", "timecode", "feet_frames", "samples", "tempo", "meter", "markers", "key", "chords"];
    let r = str_param(p, "ruler").filter(|r| ALL.contains(r)).ok_or_else(|| bad("view.ruler", "unknown ruler"))?.to_string();
    let s = e.session_mut();
    let shown = s.edit.rulers.contains(&r);
    let vis = p.get("visible").and_then(Value::as_bool).unwrap_or(!shown);
    s.edit.rulers.retain(|x| x != &r);
    if vis {
        s.edit.rulers.push(r.clone());
        s.edit.rulers.sort_by_key(|x| ALL.iter().position(|a| a == x));
    }
    Ok(json!({"ruler": r, "visible": vis}))
}

/// `value`, or the value `step` places larger (or smaller, when negative) than `current`.
fn value_or_step(p: &Value, current: GridValue) -> Option<GridValue> {
    let Some(step) = p.get("step").and_then(Value::as_i64) else { return grid_param(p, "value") };
    Some((0..step.unsigned_abs().min(16)).fold(current, |g, _| g.stepped(step > 0)))
}

/// Maps a counter format to the corresponding Grid/Nudge scale.
pub(super) fn grid_scale(format: TimeFormat) -> GridScale {
    match format {
        TimeFormat::BarsBeats => GridScale::BarsBeats,
        TimeFormat::MinSecs => GridScale::MinSecs,
        TimeFormat::Timecode => GridScale::Timecode,
        TimeFormat::FeetFrames => GridScale::FeetFrames,
        TimeFormat::Samples => GridScale::Samples,
    }
}

/// Resolves an explicit value, a step, or a scale change while preserving the current increment.
fn requested_grid_value(p: &Value, current: GridValue) -> Option<GridValue> {
    if p.get("value").is_some() || p.get("step").is_some() {
        return value_or_step(p, current);
    }
    let scale = str_param(p, "format").and_then(GridScale::from_id);
    match scale {
        Some(GridScale::ClipsMarkers) => Some(current),
        Some(scale) if current.scale() == scale => Some(current),
        Some(scale) => Some(GridValue::for_scale(scale)),
        None if p.get("follow_main").is_some() || p.get("lines").is_some() => Some(current),
        None => None,
    }
}

/// Parse grid/nudge values; legacy `1` and `1/1` mean a bar, while `whole` means four quarter notes.
pub fn grid_param(p: &Value, key: &str) -> Option<GridValue> {
    let v = p.get(key)?;
    if let Some(sec) = v.get("seconds").and_then(Value::as_f64) {
        return sec.is_finite().then_some(GridValue::Seconds(sec.clamp(0.000_01, 3600.0)));
    }
    if let Some(f) = v.get("frames").and_then(Value::as_i64) {
        return Some(GridValue::Frames(f.clamp(1, 100_000)));
    }
    if let Some(value) = v.get("timecode").and_then(Value::as_str).and_then(TimecodeValue::from_id) {
        return Some(GridValue::Timecode(value));
    }
    if let Some(value) = v.get("feet_frames").and_then(Value::as_str).and_then(FeetFramesValue::from_id) {
        return Some(GridValue::FeetFrames(value));
    }
    if let Some(n) = v.get("samples").and_then(Value::as_i64) {
        return Some(GridValue::Samples(n.clamp(1, i64::from(u32::MAX))));
    }
    let s = v.as_str()?.trim().to_ascii_lowercase();
    let triplet = s.ends_with('t') || s.contains("triplet");
    let dotted = s.ends_with('.') || s.contains("dotted");
    let core = s.replace("triplet", "").replace("dotted", "");
    let core = core.trim().trim_end_matches(['t', '.']);
    let value = match core.trim() {
        "1" | "1/1" | "1 bar" | "bar" => NoteValue::Bar,
        "whole" | "whole note" => NoteValue::Whole,
        "1/2" => NoteValue::Half,
        "1/4" => NoteValue::Quarter,
        "1/8" => NoteValue::Eighth,
        "1/16" => NoteValue::Sixteenth,
        "1/32" => NoteValue::ThirtySecond,
        "1/64" => NoteValue::SixtyFourth,
        _ => return None,
    };
    Some(GridValue::Note { value, dotted, triplet })
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_timecodes_resolve_the_same_sample_with_a_nonzero_project_origin() {
        use soundcraft_time::{FrameRate, Timecode};
        let mut e = crate::Engine::default();
        e.session_mut().frame_rate = FrameRate::Fps24;
        e.session_mut().timecode_start = e.session().sample_rate.samples(3600.0);
        let at = e.session().sample_rate.samples(61.5);
        let result = e.execute("view.secondary_timecode", &json!({"rate":"29.97 Drop","at":at})).unwrap();
        let session = e.session();
        let absolute = at + session.timecode_start;
        for (name, rate) in [("primary", FrameRate::Fps24), ("secondary", FrameRate::Fps29_97Drop)] {
            assert_eq!(result[name]["rate"], rate.label());
            let label = result[name]["text"].as_str().unwrap();
            let tc = Timecode::parse(label).unwrap();
            let frame = tc.to_samples(rate, session.sample_rate);
            assert!(frame <= absolute && (absolute - frame) as f64 <= rate.samples_per_frame(session.sample_rate));
        }
        assert_eq!(session.frame_rate, FrameRate::Fps24);
        assert_eq!(result["at"], at);
        assert!(e.execute("view.secondary_timecode", &json!({"rate":"unknown"})).is_err());
        assert_eq!(super::secondary_timecode_rate(e.session()), Some(FrameRate::Fps29_97Drop));
        assert!(e.execute("view.secondary_timecode", &json!({"rate":null})).unwrap()["secondary"].is_null());
    }

    #[test]
    fn fit_can_include_a_longer_default_edit_extent() {
        let mut engine = Engine::default();
        engine.execute("view.zoom_fit", &json!({"width_px": 1000})).unwrap();
        let ordinary = engine.session().edit.zoom.samples_per_px;

        engine.execute("view.zoom_fit", &json!({"width_px": 1000, "min_duration_seconds": 120})).unwrap();
        assert_eq!(engine.session().edit.zoom.samples_per_px, ordinary * 4.0);
        assert_eq!(engine.session().content_end(), 0);
    }

    #[test]
    fn full_session_fit_resets_waveform_zoom_without_changing_horizontal_fit() {
        let mut engine = Engine::default();
        engine.execute("view.waveform_zoom", &json!({"value": 4.0})).unwrap();
        engine.execute("view.zoom_fit", &json!({"width_px": 900})).unwrap();
        let horizontal_fit = engine.session().edit.zoom.samples_per_px;
        assert_eq!(engine.session().edit.zoom.waveform_zoom, 4.0);

        engine.execute("view.zoom_in", &json!({})).unwrap();
        engine.execute("view.zoom_fit_all", &json!({"width_px": 900})).unwrap();
        let zoom = engine.session().edit.zoom;
        assert_eq!((zoom.samples_per_px, zoom.scroll), (horizontal_fit, 0));
        assert_eq!(zoom.waveform_zoom, 1.0);
    }

    use super::*;
    use soundcraft_time::Samples;
    /// Grid values accept compact and word-form musical modifiers plus every absolute scale.
    #[test]
    fn grid_values_parse() {
        assert_eq!(grid_param(&json!({"v": "1/16"}), "v"), Some(GridValue::Note { value: NoteValue::Sixteenth, dotted: false, triplet: false }));
        assert_eq!(grid_param(&json!({"v": "1/8t"}), "v"), Some(GridValue::Note { value: NoteValue::Eighth, dotted: false, triplet: true }));
        assert_eq!(grid_param(&json!({"v": "1/8 triplet"}), "v"), Some(GridValue::Note { value: NoteValue::Eighth, dotted: false, triplet: true }));
        assert_eq!(grid_param(&json!({"v": "1/4."}), "v"), Some(GridValue::Note { value: NoteValue::Quarter, dotted: true, triplet: false }));
        for alias in ["1", "1/1"] {
            assert_eq!(grid_param(&json!({"v": alias}), "v"), Some(GridValue::Note { value: NoteValue::Bar, dotted: false, triplet: false }));
        }
        assert_eq!(grid_param(&json!({"v": "whole"}), "v"), Some(GridValue::Note { value: NoteValue::Whole, dotted: false, triplet: false }));
        assert_eq!(grid_param(&json!({"v": "whole note"}), "v"), Some(GridValue::Note { value: NoteValue::Whole, dotted: false, triplet: false }));
        assert_eq!(grid_param(&json!({"v": {"seconds": 0.5}}), "v"), Some(GridValue::Seconds(0.5)));
        assert_eq!(grid_param(&json!({"v": {"timecode": "quarter_frame"}}), "v"), Some(GridValue::Timecode(TimecodeValue::QuarterFrame)));
        assert_eq!(grid_param(&json!({"v": {"feet_frames": "foot"}}), "v"), Some(GridValue::FeetFrames(FeetFramesValue::Foot)));
        assert_eq!(grid_param(&json!({"v": "nonsense"}), "v"), None);
    }

    /// Explicit values and formats retain Follow Main only when the selected scale still matches.
    #[test]
    fn explicit_grid_and_nudge_scales_keep_follow_state_consistent() {
        for command in ["view.grid", "view.nudge"] {
            let mut e = Engine::default();
            e.execute("view.main_counter", &json!({"format": "min_secs"})).unwrap();
            e.execute(command, &json!({"follow_main": true})).unwrap();
            let result = e.execute(command, &json!({"value": {"seconds": 0.1}})).unwrap();
            assert_eq!(result["follow_main"], true);
            let result = e.execute(command, &json!({"value": {"feet_frames": "foot"}})).unwrap();
            assert_eq!(result["follow_main"], false);
            e.execute(command, &json!({"follow_main": true})).unwrap();
            let result = e.execute(command, &json!({"format": "bars_beats"})).unwrap();
            assert_eq!(result["follow_main"], false);
        }
        let mut e = Engine::default();
        e.execute("view.grid", &json!({"format": "clips_markers"})).unwrap();
        assert!(!e.session().edit.grid_follow_main);
        e.execute("view.grid", &json!({"value": {"samples": 100}})).unwrap();
        assert!(!e.session().edit.grid_clips_markers);
        assert_eq!(e.session().edit.grid, GridValue::Samples(100));
    }

    /// Historical bar aliases retain meter-dependent duration; the explicit whole note remains distinct.
    #[test]
    fn legacy_bar_aliases_and_whole_notes_remain_distinct_in_odd_meter() {
        let mut e = Engine::default();
        e.session_mut().tempo = soundcraft_time::TempoMap::new(120.0, 3, 4).unwrap();
        for (value, expected) in [("1", 72_000), ("1/1", 72_000), ("whole", 96_000)] {
            e.execute("view.grid", &json!({"value": value, "follow_main": false})).unwrap();
            let s = e.session();
            assert_eq!(s.edit.grid.step_samples(0, s.sample_rate, &s.tempo, s.frame_rate), expected);
        }
    }

    fn view(e: &Engine) -> (f64, Samples) {
        (e.session().edit.zoom.samples_per_px, e.session().edit.zoom.scroll)
    }

    #[test]
    fn zoom_by_holds_the_position_under_the_pointer() {
        let mut e = Engine::default();
        e.execute("view.zoom_set", &json!({"samples_per_px": 100.0})).unwrap();
        e.execute("view.scroll", &json!({"to": 48_000})).unwrap();
        e.execute("view.zoom_by", &json!({"factor": 2.0, "x": 300.0})).unwrap();
        assert_eq!(view(&e), (50.0, 78_000 - 300 * 50));
        e.execute("view.zoom_by", &json!({"factor": 0.5, "x": 300.0})).unwrap();
        assert_eq!(view(&e), (100.0, 48_000));
    }

    #[test]
    fn waveform_track_zoom_keeps_lane_heights_and_global_zoom_independent() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 2})).unwrap();
        let ids = e.session().tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        let heights = e.session().tracks.iter().map(|t| t.height).collect::<Vec<_>>();
        let global = e.session().edit.zoom.waveform_zoom;
        let undo_len = e.undo_history().len();
        e.mark_clean();
        e.execute("view.waveform_track_zoom", &json!({"track": ids[0], "factor": 3.0})).unwrap();
        assert_eq!(e.session().edit.zoom.waveform_zoom, global);
        e.execute("view.waveform_zoom", &json!({"factor": 2.0})).unwrap();
        let s = e.session();
        assert_eq!(track_waveform_scale(&s.edit, ids[0]), 3.0);
        assert_eq!(track_waveform_scale(&s.edit, ids[1]), 1.0);
        assert!(s.tracks.iter().map(|t| t.height).eq(heights));
        assert_eq!(s.edit.zoom.waveform_zoom, global * 2.0);
        assert_eq!(e.undo_history().len(), undo_len);
        assert!(!e.is_dirty(), "display magnification should not turn into a project edit");
    }

    #[test]
    fn matching_waveform_scales_follows_the_reordered_audio_tracks() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 3})).unwrap();
        let ids = e.session().tracks.iter().map(|t| t.id).collect::<Vec<_>>();
        for (track, value) in ids.iter().zip([2.0, 3.0, 4.0]) {
            e.execute("view.waveform_track_zoom", &json!({"track": track, "value": value})).unwrap();
        }
        e.execute("track.move", &json!({"track": ids[1], "to": 0})).unwrap();
        e.execute("view.waveform_zoom", &json!({"value": 2.0})).unwrap();
        let matched = e.execute("view.waveform_match", &json!({})).unwrap();
        assert_eq!(matched["reference"], json!(ids[1]));
        let s = e.session();
        assert!(ids.iter().all(|id| track_waveform_scale(&s.edit, *id) == 3.0));
        assert_eq!(s.edit.zoom.waveform_zoom, 2.0);
    }

    #[test]
    fn zoom_to_time_range_fits_both_edges_without_changing_the_insertion() {
        let mut e = Engine::default();
        e.execute("edit.select", &json!({"start": 96_000})).unwrap();
        let insertion = e.session().edit.selection;
        let undo_len = e.undo_history().len();
        e.execute("view.zoom_to_range", &json!({"start": 72_000, "end": 24_000, "width_px": 800.0})).unwrap();
        let (spp, scroll) = view(&e);
        assert_eq!(scroll, 24_000);
        assert!((scroll as f64 + spp * 800.0 - 72_000.0).abs() <= 1.0);
        assert_eq!(e.session().edit.selection, insertion);
        assert_eq!(e.undo_history().len(), undo_len);
    }

    #[test]
    fn musical_timeline_keeps_the_sample_under_the_pointer_during_zoom() {
        let mut e = Engine::default();
        e.execute("event.tempo", &json!({"at": 96_000, "bpm": 60})).unwrap();
        let original = e.session_arc();
        let transport = e.transport.position;
        e.execute("view.timeline_scale", &json!({"scale": "musical"})).unwrap();
        e.execute("view.zoom_set", &json!({"samples_per_px": 300.0})).unwrap();
        let under_pointer = |s: &soundcraft_model::Session| {
            let axis = TimelineAxis::new(s);
            axis.unproject(axis.project(s.edit.zoom.scroll) + 480.0 * s.edit.zoom.samples_per_px)
        };
        let before = under_pointer(e.session());
        assert_eq!(before, 192_000);
        e.execute("view.zoom_by", &json!({"factor": 2.0, "x": 480.0})).unwrap();
        assert!((under_pointer(e.session()) - before).abs() <= 1);
        assert_eq!(e.session().tempo, original.tempo);
        assert_eq!(e.transport.position, transport);
    }

    #[test]
    fn zoom_in_brings_an_offscreen_edit_cursor_into_view() {
        let mut e = Engine::default();
        e.execute("view.zoom_set", &json!({"samples_per_px": 100.0})).unwrap();
        e.execute("edit.select", &json!({"start": 1_000_000, "end": 1_000_000})).unwrap();
        e.execute("view.zoom_in", &json!({})).unwrap();
        let (spp, scroll) = view(&e);
        let x = (1_000_000.0 - scroll as f64) / spp;
        assert!((x - OFFSCREEN_CURSOR_PX).abs() < 1.0, "cursor at {x}px");
    }

    #[test]
    fn zoom_and_scroll_stay_in_range() {
        let mut e = Engine::default();
        e.execute("edit.select", &json!({"start": 0, "end": 4_000_000_000_i64})).unwrap();
        e.execute("view.zoom_to_selection", &json!({})).unwrap();
        assert_eq!(view(&e).0, MAX_SPP);
        e.execute("view.zoom_by", &json!({"factor": 1e12, "x": 0.0})).unwrap();
        assert_eq!(view(&e).0, MIN_SPP);
        e.execute("view.zoom_by", &json!({"factor": 1e-300, "x": 1e300})).unwrap();
        assert_eq!(view(&e), (MAX_SPP, 0));
        for bad in [json!(0.0), json!(-2.0), json!("2"), json!(null)] {
            assert!(e.execute("view.zoom_by", &json!({"factor": bad})).is_err(), "{bad}");
        }
        e.execute("view.scroll", &json!({"by_px": 1e300})).unwrap();
        assert_eq!(view(&e).1, MAX_POSITION);
        e.execute("view.scroll", &json!({"by_px": -1e300})).unwrap();
        assert_eq!(view(&e).1, 0);
    }

    #[test]
    fn view_commands_skip_undo_the_journal_and_session_copies() {
        let mut e = Engine::default();
        let t = e.execute("track.new", &json!({})).unwrap()["tracks"][0].clone();
        let steps = e.undo_history().len();
        for db in [-1.0, -2.0] {
            e.execute_merged("mix.volume", &json!({"track": t, "db": db}), "fader").unwrap();
            e.execute("view.scroll", &json!({"by_px": 5.0})).unwrap();
        }
        assert_eq!(e.undo_history().len(), steps + 1);
        let state = |e: &Engine| (std::ptr::from_ref(e.session()), e.revision, e.journal.len());
        let before = state(&e);
        e.execute("view.zoom_by", &json!({"factor": 2.0})).unwrap();
        e.execute("view.scroll", &json!({"by_px": 1.0})).unwrap();
        assert_eq!(state(&e), before);
    }

    /// Grid and Nudge steps drive edit movement while preserving their selected increments.
    #[test]
    fn grid_and_nudge_values_step_and_nudges_can_use_the_next_value() {
        let mut e = Engine::default();
        e.execute("view.grid", &json!({"value": "1/16"})).unwrap();
        e.execute("view.grid", &json!({"step": 2})).unwrap();
        assert_eq!(e.session().edit.grid.label(), "1/4 note");
        e.execute("view.grid", &json!({"step": -1})).unwrap();
        assert_eq!(e.session().edit.grid.label(), "1/8 note");
        e.execute("view.nudge", &json!({"value": {"seconds": 0.01}})).unwrap();
        e.execute("view.nudge", &json!({"step": i64::MIN})).unwrap();
        assert_eq!(e.session().edit.nudge, GridValue::Seconds(0.001));
        assert!(e.execute("view.nudge", &json!({"step": "up"})).is_err());
        let t = e.execute("track.new", &json!({})).unwrap()["tracks"][0].clone();
        e.execute("view.nudge", &json!({"value": "1/16"})).unwrap();
        e.execute("edit.select", &json!({"tracks": [t], "start": 0, "end": 1000})).unwrap();
        e.execute("edit.nudge", &json!({"direction": 1, "next": true})).unwrap();
        assert_eq!(e.session().edit.selection.start, 12_000);
        e.execute("edit.nudge", &json!({"direction": -1})).unwrap();
        assert_eq!(e.session().edit.selection.start, 6_000);
        assert_eq!(e.session().edit.nudge.label(), "1/16 note");
    }

    /// Grid and Nudge expose independent scale-following state, while Clips/Markers remains Grid-only.
    #[test]
    fn grid_and_nudge_choose_scales_follow_the_main_counter_and_keep_clips_markers_grid_only() {
        let mut e = Engine::default();
        e.execute("view.grid", &json!({"format": "timecode", "follow_main": false})).unwrap();
        assert_eq!(e.session().edit.grid, GridValue::Timecode(TimecodeValue::Frame));
        e.execute("view.grid", &json!({"value": {"timecode": "quarter_frame"}})).unwrap();
        e.execute("view.grid", &json!({"format": "clips_markers", "follow_main": false})).unwrap();
        assert_eq!(e.session().edit.grid, GridValue::Timecode(TimecodeValue::QuarterFrame));
        assert!(e.session().edit.grid_clips_markers);
        assert!(e.execute("view.nudge", &json!({"format": "clips_markers"})).is_err());

        e.execute("view.grid", &json!({"follow_main": true})).unwrap();
        e.execute("view.nudge", &json!({"follow_main": true})).unwrap();
        assert_eq!((e.session().edit.grid, e.session().edit.nudge), (GridValue::Seconds(1.0), GridValue::Seconds(1.0)));
        assert!(!e.session().edit.grid_clips_markers);
        e.execute("view.main_counter", &json!({"format": "samples"})).unwrap();
        assert_eq!((e.session().edit.grid, e.session().edit.nudge), (GridValue::Samples(100), GridValue::Samples(100)));
        assert!(e.session().edit.grid_follow_main && e.session().edit.nudge_follow_main);

        e.execute("view.grid", &json!({"format": "bars_beats", "follow_main": false})).unwrap();
        assert_eq!(e.session().edit.grid, GridValue::default());
        assert!(!e.session().edit.grid_follow_main);
        e.execute("view.main_counter", &json!({"format": "timecode"})).unwrap();
        assert_eq!(e.session().edit.grid, GridValue::default());
        assert_eq!(e.session().edit.nudge, GridValue::Timecode(TimecodeValue::Frame));
    }
}
