//! Zoom Toggle: zoom in on the edit selection, then back out to the view before. Cancel Zoom Toggle turns it off
//! and keeps the current view.
use super::{CommandSpec, always, bool_or, f64_or};
use soundcraft_model::{Session, TimelineAxis, TrackHeight, TrackId, TrackKind, ZoomToggle};
use soundcraft_time::{MAX_POSITION, Range};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};

// Historical ZoomToggle snapshots store only heights and horizontal zoom. Keep the original
// view strings in saved edit flags so older project files still use that snapshot format.
const ORIGINAL_VIEW: &str = "view.zoom_toggle.original_track_view.";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "view.zoom_toggle", "Zoom Toggle", [], None, "{width_px?: 1200, height_px?: 600, last_scale?: false, collapse_range?: false, waveforms_and_notes?: false}", always, toggle),
        cmd!(noundo "view.zoom_toggle_cancel", "Cancel Zoom Toggle", [], Some("Alt+Shift+E"), "{}", always, cancel),
    ]
}

/// Forget the view Zoom Toggle would go back to, keeping the current view.
fn cancel(e: &mut Engine, _: &Value) -> Result<Value> {
    remember_scale(e);
    let s = e.session_mut();
    let was_on = s.edit.zoom_toggle.take().is_some();
    s.edit.flags.retain(|flag| !flag.starts_with(ORIGINAL_VIEW));
    Ok(json!({"on": false, "canceled": was_on}))
}

fn remember_scale(e: &mut Engine) {
    let edit = &e.session().edit;
    if edit.zoom_toggle.is_some() && edit.zoom.samples_per_px.is_finite() {
        e.last_zoom_toggle_scale = Some(edit.zoom.samples_per_px);
    }
}

fn switch_track_views(s: &mut Session) {
    let targets = s
        .tracks
        .iter()
        .filter(|t| s.edit.selected_tracks.contains(&t.id) && s.track_shown(t))
        .filter_map(|t| match t.kind {
            TrackKind::Audio => Some((t.id, "waveform")),
            TrackKind::Midi | TrackKind::Instrument => Some((t.id, "notes")),
            _ => None,
        })
        .collect::<Vec<_>>();
    for (id, view) in targets {
        if let Some(track) = s.track_mut(id) {
            let original = std::mem::replace(&mut track.view, view.to_owned());
            s.edit.flags.insert(format!("{ORIGINAL_VIEW}{}.{original}", id.0));
        }
    }
}

fn restore_track_views(s: &mut Session) {
    let mut original = Vec::new();
    s.edit.flags.retain(|flag| {
        let Some(value) = flag.strip_prefix(ORIGINAL_VIEW) else { return true };
        if let Some((id, view)) = value.split_once('.')
            && let Ok(id) = id.parse::<u64>()
        {
            original.push((TrackId(id), view.to_owned()));
        }
        false
    });
    for (id, view) in original {
        if let Some(track) = s.track_mut(id) {
            track.view = view;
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
        restore_track_views(s);
        return Ok(json!({"on": false}));
    }
    s.edit.flags.retain(|flag| !flag.starts_with(ORIGINAL_VIEW));
    if bool_or(p, "waveforms_and_notes", false) {
        switch_track_views(s);
    }
    let heights: Vec<_> = s.tracks.iter().filter(|t| !t.hidden && s.edit.selected_tracks.contains(&t.id)).map(|t| (t.id, t.height)).collect();
    // Rows sit 1 point apart.
    let each = f64_or(p, "height_px", 600.0) / heights.len().max(1) as f64 - 1.0;
    let fit = TrackHeight::Fit(each.clamp(16.0, f64::from(u16::MAX)) as u16);
    for t in s.tracks.iter_mut().filter(|t| heights.iter().any(|(id, _)| *id == t.id)) {
        t.height = fit;
    }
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
