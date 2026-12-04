//! Zoom Toggle: zoom in on the edit selection, then back out to the view before. Cancel Zoom Toggle turns it off
//! and keeps the current view.
use super::{CommandSpec, always, bool_or, f64_or};
use soundcraft_model::{EditState, Session, TimelineAxis, Track, TrackHeight, TrackId, TrackKind, ZoomToggle};
use soundcraft_time::{GridValue, MAX_POSITION, Range};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};

// Historical ZoomToggle snapshots store only heights and horizontal zoom. Keep the original
// view strings in saved edit flags so older project files still use that snapshot format.
const ORIGINAL_VIEW: &str = "view.zoom_toggle.original_track_view.";
const NORMAL_GRID: &str = "view.zoom_toggle.grid.normal.";
const ZOOMED_GRID: &str = "view.zoom_toggle.grid.zoomed.";
const FOLLOW_HEIGHT: &str = "view.zoom_toggle.follow_height_px";
const FOLLOW_DATA_VIEWS: &str = "view.zoom_toggle.follow_data_views";

/// Settings read by the Grid control, grid drawing, and snapping. Nudge is separate.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct GridSnapshot {
    grid: GridValue,
    follow_main: bool,
    clips_markers: bool,
    lines: bool,
}

impl GridSnapshot {
    fn capture(edit: &EditState) -> Self {
        Self { grid: edit.grid, follow_main: edit.grid_follow_main, clips_markers: edit.grid_clips_markers, lines: edit.grid_lines }
    }

    fn load(edit: &EditState, prefix: &str) -> Option<Self> {
        edit.flags.iter().filter_map(|flag| flag.strip_prefix(prefix)).find_map(|data| serde_json::from_str(data).ok())
    }

    fn store(self, edit: &mut EditState, prefix: &str) {
        if let Ok(data) = serde_json::to_string(&self) {
            edit.flags.retain(|flag| !flag.starts_with(prefix));
            edit.flags.insert(format!("{prefix}{data}"));
        }
    }

    fn apply(self, edit: &mut EditState) {
        let main_scale = super::view::grid_scale(edit.main_counter);
        edit.grid = if self.follow_main && self.grid.scale() != main_scale { GridValue::for_scale(main_scale) } else { self.grid };
        edit.grid_follow_main = self.follow_main;
        edit.grid_clips_markers = self.clips_markers && !self.follow_main;
        edit.grid_lines = self.lines;
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "view.zoom_toggle", "Zoom Toggle", [], None, "{width_px?: 1200, height_px?: 600, last_scale?: false, collapse_range?: false, waveforms_and_notes?: false, separate_grid?: false, follow_selection?: false}", always, toggle),
        cmd!(noundo "view.zoom_toggle_cancel", "Cancel Zoom Toggle", [], Some("Alt+Shift+E"), "{}", always, cancel),
    ]
}

/// Forget the view Zoom Toggle would go back to, keeping the current view.
fn cancel(e: &mut Engine, _: &Value) -> Result<Value> {
    remember_scale(e);
    let s = e.session_mut();
    let was_on = s.edit.zoom_toggle.take().is_some();
    s.edit.flags.retain(|flag| !flag.starts_with(ORIGINAL_VIEW));
    clear_follow(&mut s.edit);
    if was_on {
        leave_zoom_grid(&mut s.edit, true);
    }
    Ok(json!({"on": false, "canceled": was_on}))
}

fn remember_scale(e: &mut Engine) {
    let edit = &e.session().edit;
    if edit.zoom_toggle.is_some() && edit.zoom.samples_per_px.is_finite() {
        e.last_zoom_toggle_scale = Some(edit.zoom.samples_per_px);
    }
}

fn switch_track_view(track: &mut Track) -> Option<String> {
    let view = match track.kind {
        TrackKind::Audio => "waveform",
        TrackKind::Midi | TrackKind::Instrument => "notes",
        _ => return None,
    };
    Some(std::mem::replace(&mut track.view, view.to_owned()))
}

fn clear_follow(edit: &mut EditState) {
    edit.values.remove(FOLLOW_HEIGHT);
    edit.flags.remove(FOLLOW_DATA_VIEWS);
}

fn selected_zoom_tracks(s: &Session, follow: bool) -> Vec<TrackId> {
    s.tracks.iter().filter(|t| !t.hidden && s.edit.selected_tracks.contains(&t.id) && (!follow || s.track_shown(t))).map(|t| t.id).collect()
}

/// Keep the original settings for tracks that stay selected and restore those leaving the fit.
fn fit_tracks(
    s: &mut Session,
    previous: &[(TrackId, TrackHeight)],
    targets: &[TrackId],
    height_px: f64,
    data_views: bool,
) -> Vec<(TrackId, TrackHeight)> {
    for &(id, height) in previous.iter().filter(|(id, _)| !targets.contains(id)) {
        if let Some(track) = s.track_mut(id) {
            track.height = height;
        }
    }
    restore_track_views(s, |id| !targets.contains(&id));
    // Rows sit 1 point apart.
    let each = height_px / targets.len().max(1) as f64 - 1.0;
    let fit = TrackHeight::Fit(each.clamp(16.0, f64::from(u16::MAX)) as u16);
    let mut heights = Vec::with_capacity(targets.len());
    for &id in targets {
        let saved_height = previous.iter().find(|(track, _)| *track == id).map(|(_, height)| *height);
        let switch_view = data_views && saved_height.is_none() && s.track(id).is_some_and(|t| s.track_shown(t));
        if let Some(track) = s.track_mut(id) {
            heights.push((id, saved_height.unwrap_or(track.height)));
            track.height = fit;
            if switch_view && let Some(original) = switch_track_view(track) {
                s.edit.flags.insert(format!("{ORIGINAL_VIEW}{}.{original}", id.0));
            }
        }
    }
    heights
}

fn restore_track_views(s: &mut Session, restore: impl Fn(TrackId) -> bool) {
    let mut original = Vec::new();
    s.edit.flags.retain(|flag| {
        let Some(value) = flag.strip_prefix(ORIGINAL_VIEW) else { return true };
        let Some((id, view)) = value.split_once('.') else { return false };
        let Ok(id) = id.parse::<u64>().map(TrackId) else { return false };
        if !restore(id) {
            return true;
        }
        original.push((id, view.to_owned()));
        false
    });
    for (id, view) in original {
        if let Some(track) = s.track_mut(id) {
            track.view = view;
        }
    }
}

pub(super) fn follow_selected_tracks(e: &mut Engine) {
    let s = e.session();
    let Some(back) = &s.edit.zoom_toggle else { return };
    let Some(height_px) = s.edit.values.get(FOLLOW_HEIGHT).copied().filter(|n| n.is_finite()) else { return };
    let targets = selected_zoom_tracks(s, true);
    if back.heights.iter().map(|(id, _)| id).eq(&targets) {
        return;
    }
    let previous = back.heights.clone();
    let data_views = s.edit.flag(FOLLOW_DATA_VIEWS);
    let s = e.session_mut();
    let heights = fit_tracks(s, &previous, &targets, height_px, data_views);
    if let Some(back) = &mut s.edit.zoom_toggle {
        back.heights = heights;
    }
}

fn leave_zoom_grid(edit: &mut EditState, keep_zoomed: bool) {
    let normal = GridSnapshot::load(edit, NORMAL_GRID);
    edit.flags.retain(|flag| !flag.starts_with(NORMAL_GRID));
    if let Some(normal) = normal {
        GridSnapshot::capture(edit).store(edit, ZOOMED_GRID);
        if !keep_zoomed {
            normal.apply(edit);
        }
    }
}

fn toggle(e: &mut Engine, p: &Value) -> Result<Value> {
    remember_scale(e);
    let last_scale = e.last_zoom_toggle_scale.filter(|_| bool_or(p, "last_scale", false));
    let s = e.session_mut();
    if let Some(back) = s.edit.zoom_toggle.take() {
        s.edit.zoom.samples_per_px = back.samples_per_px.clamp(0.25, 1_000_000.0);
        s.edit.zoom.scroll = back.scroll.clamp(0, MAX_POSITION);
        for t in &mut s.tracks {
            t.height = back.heights.iter().find(|(id, _)| *id == t.id).map_or(t.height, |(_, h)| *h);
        }
        restore_track_views(s, |_| true);
        leave_zoom_grid(&mut s.edit, false);
        clear_follow(&mut s.edit);
        return Ok(json!({"on": false}));
    }
    s.edit.flags.retain(|flag| !flag.starts_with(ORIGINAL_VIEW));
    clear_follow(&mut s.edit);
    s.edit.flags.retain(|flag| !flag.starts_with(NORMAL_GRID));
    if bool_or(p, "separate_grid", false) {
        GridSnapshot::capture(&s.edit).store(&mut s.edit, NORMAL_GRID);
        if let Some(zoomed) = GridSnapshot::load(&s.edit, ZOOMED_GRID) {
            zoomed.apply(&mut s.edit);
        }
    }
    let data_views = bool_or(p, "waveforms_and_notes", false);
    let follow = bool_or(p, "follow_selection", false);
    let height_px = f64_or(p, "height_px", 600.0);
    if follow {
        s.edit.values.insert(FOLLOW_HEIGHT.to_owned(), height_px);
        s.edit.set_flag(FOLLOW_DATA_VIEWS, data_views);
    }
    let targets = selected_zoom_tracks(s, follow);
    let heights = fit_tracks(s, &[], &targets, height_px, data_views);
    let r = s.edit.selection;
    let axis = TimelineAxis::new(s);
    let span = axis.project(r.end) - axis.project(r.start);
    let z = &mut s.edit.zoom;
    s.edit.zoom_toggle = Some(ZoomToggle { samples_per_px: z.samples_per_px, scroll: z.scroll, heights });
    if let Some(scale) = last_scale {
        z.samples_per_px = scale.clamp(0.25, 1_000_000.0);
    } else if !r.is_empty() {
        z.samples_per_px = (span / f64_or(p, "width_px", 1200.0).max(100.0)).clamp(0.25, 1_000_000.0);
    }
    if last_scale.is_some() || !r.is_empty() {
        z.scroll = r.start;
    }
    if !r.is_empty() && bool_or(p, "collapse_range", false) {
        s.edit.selection = Range::point(r.start);
        s.edit.selected_clips.clear();
        if s.edit.link_timeline_edit {
            s.edit.timeline_selection = s.edit.selection;
        }
    }
    Ok(json!({"on": true}))
}

#[cfg(test)]
mod tests {
    use super::TrackHeight::{Fit, Large, Medium};
    use super::*;
    use soundcraft_model::ChannelFormat;
    use soundcraft_time::Samples;

    fn engine(select: Value) -> Engine {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 3})).unwrap();
        e.execute("view.zoom_set", &json!({"samples_per_px": 500.0})).unwrap();
        e.execute("view.scroll", &json!({"to": 1000})).unwrap();
        e.execute("edit.select", &select).unwrap();
        e
    }

    fn view(e: &Engine) -> (f64, Samples, Vec<TrackHeight>) {
        let s = e.session();
        (s.edit.zoom.samples_per_px, s.edit.zoom.scroll, s.tracks.iter().map(|t| t.height).collect())
    }

    #[test]
    fn the_selection_fills_the_window_and_toggling_again_goes_back() {
        let mut e = engine(json!({"tracks": ["Audio 1", "Audio 3"], "start": 48_000, "end": 96_000}));
        let steps = e.undo_history().len();
        assert_eq!(e.execute("view.zoom_toggle", &json!({"width_px": 1000.0, "height_px": 500.0})).unwrap(), json!({"on": true}));
        assert_eq!(view(&e), (48.0, 48_000, vec![Fit(249), Medium, Fit(249)]));
        e.execute("view.zoom_in", &json!({})).unwrap();
        e.execute("track.height", &json!({"tracks": ["Audio 2"], "height": "large"})).unwrap();
        assert_eq!(e.execute("view.zoom_toggle", &json!({})).unwrap(), json!({"on": false}));
        assert_eq!(view(&e), (500.0, 1000, vec![Medium, Large, Medium]));
        assert_eq!(e.undo_history().len(), steps + 1);
        e.execute("edit.select", &json!({"tracks": ["Audio 2"], "start": 5000})).unwrap();
        e.execute("view.zoom_toggle", &json!({"height_px": 300.0})).unwrap();
        assert_eq!(view(&e), (500.0, 1000, vec![Medium, Fit(299), Medium]));
    }

    #[test]
    fn cancel_keeps_the_zoomed_view_and_the_next_toggle_zooms_in_again() {
        let mut e = engine(json!({"tracks": ["Audio 1", "Audio 3"], "start": 48_000, "end": 96_000}));
        e.execute("view.zoom_toggle", &json!({"width_px": 1000.0, "height_px": 500.0})).unwrap();
        let zoomed = view(&e);
        assert_eq!(e.execute("view.zoom_toggle_cancel", &json!({})).unwrap(), json!({"on": false, "canceled": true}));
        assert_eq!(e.session().edit.zoom_toggle, None);
        assert_eq!(view(&e), zoomed, "cancel keeps the view Zoom Toggle zoomed in to");
        assert_eq!(e.execute("view.zoom_toggle_cancel", &json!({})).unwrap(), json!({"on": false, "canceled": false}));
        assert_eq!(view(&e), zoomed);
        e.execute("view.zoom_set", &json!({"samples_per_px": 200.0})).unwrap();
        assert_eq!(e.execute("view.zoom_toggle", &json!({"width_px": 1000.0, "height_px": 500.0})).unwrap(), json!({"on": true}));
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_eq!(view(&e), (200.0, 48_000, vec![Fit(249), Medium, Fit(249)]), "the toggle goes back to the view it saw after the cancel");
        let spec = crate::cmd::command_specs().iter().find(|c| c.id == "view.zoom_toggle_cancel").unwrap();
        assert_eq!(spec.shortcut, Some("Alt+Shift+E"));
    }

    #[test]
    fn last_scale_reuses_a_zoomed_view_at_a_different_range() {
        let mut e = engine(json!({"start": 48_000, "end": 96_000}));
        e.execute("view.zoom_toggle", &json!({"width_px": 1000.0})).unwrap();
        e.execute("view.zoom_in", &json!({})).unwrap();
        let previous_scale = view(&e).0;
        e.execute("view.zoom_toggle", &json!({})).unwrap();

        e.execute("edit.select", &json!({"start": 96_000, "end": 192_000})).unwrap();
        e.execute("view.zoom_toggle", &json!({"width_px": 1000.0, "last_scale": true})).unwrap();
        assert_eq!((view(&e).0, view(&e).1), (previous_scale, 96_000));
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_eq!(view(&e).0, 500.0);
    }

    #[test]
    fn zoom_toggle_restores_only_the_changed_track_views_after_reopening() {
        let mut s = Session::default();
        let audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio"));
        let midi = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("MIDI"));
        let untouched = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unselected"));
        let aux = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Aux"));
        let hidden = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Hidden"));
        s.track_mut(hidden).unwrap().hidden = true;
        let original = [(audio, "plugin:a:output.gain"), (midi, "regions"), (untouched, "blocks"), (aux, "pan"), (hidden, "volume")];
        for (id, view) in original {
            s.track_mut(id).unwrap().view = view.to_owned();
        }
        let expected = [(audio, "waveform"), (midi, "notes"), (untouched, "blocks"), (aux, "pan"), (hidden, "volume")];
        let assert_views = |e: &Engine, views: [(TrackId, &str); 5]| {
            for (track, view) in views {
                assert_eq!(e.session().track(track).unwrap().view, view);
            }
        };
        let mut e = Engine::new(s);
        e.execute("edit.select", &json!({"tracks": [audio, midi, aux, hidden], "start": 48_000, "end": 96_000})).unwrap();

        e.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_views(&e, original);
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        e.execute("view.zoom_toggle", &json!({"waveforms_and_notes": true})).unwrap();
        assert_views(&e, expected);

        // A different selection when reopening must not change which views get restored.
        e.execute("edit.select", &json!({"tracks": [untouched]})).unwrap();
        let (bytes, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Zoom Toggle.scraftz", &bytes).unwrap();
        assert_views(&reopened, expected);
        assert_eq!(reopened.execute("view.zoom_toggle", &json!({})).unwrap(), json!({"on": false}));
        assert_views(&reopened, original);
        assert!(!reopened.session().edit.flags.iter().any(|flag| flag.starts_with(ORIGINAL_VIEW)));
        assert_eq!(reopened.session().edit.selected_tracks, [untouched]);
    }

    #[test]
    fn cancel_zoom_toggle_keeps_the_changed_data_view_as_its_new_baseline() {
        let mut e = engine(json!({"tracks": ["Audio 1"], "start": 48_000, "end": 96_000}));
        let audio = e.session().tracks[0].id;
        e.execute("track.view", &json!({"track": audio, "view": "volume"})).unwrap();
        e.execute("view.zoom_toggle", &json!({"waveforms_and_notes": true})).unwrap();
        e.execute("view.zoom_toggle_cancel", &json!({})).unwrap();
        assert_eq!(e.session().track(audio).unwrap().view, "waveform");
        assert!(!e.session().edit.flags.iter().any(|flag| flag.starts_with(ORIGINAL_VIEW)));
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_eq!(e.session().track(audio).unwrap().view, "waveform");
    }

    #[test]
    fn zoom_toggle_follows_audio_and_midi_selection_only_when_enabled() {
        for follow in [false, true] {
            let mut s = Session::default();
            let audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Voice"));
            let midi = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Keys"));
            let audio_view = (TrackHeight::Small, "volume");
            let midi_view = (Large, "regions");
            for (id, (height, view)) in [(audio, audio_view), (midi, midi_view)] {
                let track = s.track_mut(id).unwrap();
                track.height = height;
                track.view = view.to_owned();
            }
            let mode = |e: &Engine, id: TrackId| {
                let track = e.session().track(id).unwrap();
                (track.height, track.view.clone())
            };
            let owned = |(height, view): (TrackHeight, &str)| (height, view.to_owned());
            let mut e = Engine::new(s);
            e.execute("view.grid", &json!({"value": "1/2"})).unwrap();
            let normal_grid = GridSnapshot::capture(&e.session().edit);
            e.execute("edit.select", &json!({"tracks": [audio], "start": 48_000, "end": 96_000})).unwrap();
            let mut zoom = json!({"height_px": 400, "width_px": 800, "waveforms_and_notes": true, "separate_grid": true});
            if follow {
                zoom["follow_selection"] = json!(true);
            }
            e.execute("view.zoom_toggle", &zoom).unwrap();
            e.execute("view.zoom_in", &json!({})).unwrap();
            e.execute("view.grid", &json!({"value": "1/32t"})).unwrap();
            let horizontal = (view(&e).0, view(&e).1);
            let zoom_grid = GridSnapshot::capture(&e.session().edit);
            assert_eq!(mode(&e, audio), owned((Fit(399), "waveform")));
            assert_eq!(mode(&e, midi), owned(midi_view));

            e.execute("edit.select", &json!({"tracks": [audio, midi]})).unwrap();
            if follow {
                assert_eq!(mode(&e, audio), owned((Fit(199), "waveform")));
                assert_eq!(mode(&e, midi), owned((Fit(199), "notes")));
            }
            e.execute("edit.select", &json!({"tracks": [midi], "start": 120_000})).unwrap();
            if follow {
                assert_eq!(mode(&e, audio), owned(audio_view));
                assert_eq!(mode(&e, midi), owned((Fit(399), "notes")));
            } else {
                assert_eq!(mode(&e, audio), owned((Fit(399), "waveform")));
                assert_eq!(mode(&e, midi), owned(midi_view));
            }
            assert_eq!((view(&e).0, view(&e).1), horizontal);
            assert_eq!(GridSnapshot::capture(&e.session().edit), zoom_grid);

            e.execute("view.zoom_toggle", &json!({})).unwrap();
            assert_eq!(mode(&e, audio), owned(audio_view));
            assert_eq!(mode(&e, midi), owned(midi_view));
            assert_eq!(GridSnapshot::capture(&e.session().edit), normal_grid);
            assert_eq!(e.session().edit.selected_tracks, [midi]);
            assert!(!e.session().edit.values.contains_key(FOLLOW_HEIGHT));
            assert!(!e.session().edit.flag(FOLLOW_DATA_VIEWS));
        }
    }

    #[test]
    fn separate_zoom_grid_restores_both_grids_and_does_not_move_clips_after_reopening() {
        let mut e = Engine::default();
        let track = e.execute("track.new", &json!({"kind": "midi"})).unwrap()["tracks"][0].clone();
        e.execute("midi.new_clip", &json!({"track": track, "start": 12_345, "end": 50_001})).unwrap();
        e.execute("edit.select", &json!({"tracks": [track], "start": 10_000, "end": 60_000})).unwrap();
        e.execute("view.grid", &json!({"value": "1/2", "lines": false, "follow_main": false})).unwrap();
        e.execute("view.nudge", &json!({"value": {"frames": 3}})).unwrap();
        let normal = GridSnapshot::capture(&e.session().edit);
        let nudge = e.session().edit.nudge;
        let clips = e.session().tracks[0].clips().to_vec();

        e.execute("view.zoom_toggle", &json!({"separate_grid": true})).unwrap();
        assert_eq!(GridSnapshot::capture(&e.session().edit), normal, "the first entry starts with the normal grid");
        e.execute("view.grid", &json!({"value": "1/64t", "lines": true})).unwrap();
        let fine = GridSnapshot::capture(&e.session().edit);
        assert_ne!(fine, normal);

        let (bytes, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Zoom grid.scraftz", &bytes).unwrap();
        assert_eq!(GridSnapshot::capture(&reopened.session().edit), fine);
        reopened.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_eq!(GridSnapshot::capture(&reopened.session().edit), normal);

        reopened.execute("view.zoom_toggle", &json!({"separate_grid": true})).unwrap();
        assert_eq!(GridSnapshot::capture(&reopened.session().edit), fine);
        reopened.execute("view.grid", &json!({"format": "clips_markers"})).unwrap();
        reopened.execute("view.zoom_toggle", &json!({"separate_grid": true})).unwrap();
        assert_eq!(GridSnapshot::capture(&reopened.session().edit), normal);
        reopened.execute("view.zoom_toggle", &json!({"separate_grid": true})).unwrap();
        assert_eq!(GridSnapshot::capture(&reopened.session().edit), GridSnapshot { clips_markers: true, ..fine });
        assert_eq!(reopened.session().tracks[0].clips(), clips);
        assert_eq!(reopened.session().edit.nudge, nudge);
    }

    #[test]
    fn zoom_toggle_shares_the_grid_by_default_and_cancel_keeps_the_active_grid() {
        let mut e = engine(json!({"start": 10_000, "end": 60_000}));
        e.execute("view.grid", &json!({"value": "1/2"})).unwrap();
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        e.execute("view.grid", &json!({"value": "1/8"})).unwrap();
        let shared = GridSnapshot::capture(&e.session().edit);
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_eq!(GridSnapshot::capture(&e.session().edit), shared);

        e.execute("view.zoom_toggle", &json!({"separate_grid": true})).unwrap();
        e.execute("view.grid", &json!({"value": {"samples": 2}})).unwrap();
        let active = GridSnapshot::capture(&e.session().edit);
        e.execute("view.zoom_toggle_cancel", &json!({})).unwrap();
        assert_eq!(GridSnapshot::capture(&e.session().edit), active);
        assert!(GridSnapshot::load(&e.session().edit, NORMAL_GRID).is_none());
        assert_eq!(GridSnapshot::load(&e.session().edit, ZOOMED_GRID), Some(active));
    }

    #[test]
    fn collapsing_the_range_keeps_the_fit_and_respects_timeline_linking() {
        let initial = Range::new(48_000, 96_000);
        for linked in [false, true] {
            let mut e = engine(json!({"tracks": ["Audio 2"], "start": initial.start, "end": initial.end}));
            e.session_mut().edit.link_timeline_edit = linked;
            e.execute("view.zoom_toggle", &json!({"width_px": 1000.0, "collapse_range": true})).unwrap();
            let edit = &e.session().edit;
            assert_eq!((edit.zoom.samples_per_px, edit.zoom.scroll), (48.0, initial.start));
            assert_eq!(edit.selection, Range::point(initial.start));
            assert_eq!(edit.timeline_selection, if linked { edit.selection } else { initial });
            assert_eq!(edit.selected_tracks, [e.session().tracks[1].id]);
        }
    }

    #[test]
    fn hostile_sizes_and_stored_views_stay_in_range() {
        let mut e = engine(json!({"tracks": ["Audio 1"], "start": 0, "end": MAX_POSITION}));
        e.execute("view.zoom_toggle", &json!({"width_px": -5.0, "height_px": 1e300})).unwrap();
        assert_eq!((view(&e).0, view(&e).2[0]), (1_000_000.0, Fit(u16::MAX)));
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        e.execute("view.zoom_toggle", &json!({"width_px": "wide", "height_px": -1.0})).unwrap();
        assert_eq!(view(&e).2[0], Fit(16));
        let audio_1 = e.session().tracks[0].id;
        let heights = vec![(TrackId(9999), TrackHeight::Jumbo), (audio_1, Fit(0))];
        e.session_mut().edit.zoom_toggle = Some(ZoomToggle { samples_per_px: -1.0, scroll: Samples::MIN, heights });
        e.execute("view.zoom_toggle", &json!({})).unwrap();
        assert_eq!(view(&e), (0.25, 0, vec![Fit(0), Medium, Medium]));
        assert_eq!(Fit(0).points(), 16.0);
    }
}
