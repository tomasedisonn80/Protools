use super::automation::{draw_automation, draw_pencil_pattern, draw_volume_composite};
use super::clips::{ClipLane, GridLines, clip_cuts, draw_clip, draw_live_take, draw_strip_silence};
use super::drag::drag_snap_excluding;
use super::header::{header_column, track_header};
use super::input::{composite_interaction, lane_interaction};
use super::layout::{Column, STRIP_W, lane_rect, sample_at, x_of};
use super::{
    Align2, AutoParam, ClipId, Range, Rect, Samples, Sense, Session, SoundApp, Stroke, StrokeKind, Tokens, Track, TrackHeight, TrackId, TrackKind,
    Ui, json, ops, pos2, regular, rgb, vec2,
};

use soundcraft_engine::cmd::ELASTIC_ANALYSIS_VIEW;
use soundcraft_model::{TrackPitch, VOLUME_COMPOSITE_VIEW, header_selection, playlist_lane, track_has_volume_trim};

pub(super) fn in_edit_window(s: &Session, t: &Track) -> bool {
    ops::shown(s, t)
}

pub(crate) fn create_track_from_last(app: &mut SoundApp, audio: bool) {
    let _ = app.run("track.new_from_last", json!({"audio": audio}));
}

pub(crate) fn create_track_context_menu(app: &mut SoundApp, ui: &mut Ui) {
    for (label, audio) in [("Create Track with Last Settings", false), ("Create Audio Track with Last Width", true)] {
        if ui.button(crate::localization::text(label)).clicked() {
            create_track_from_last(app, audio);
            ui.close();
        }
    }
}

/// Pro Tools' rule for track height: Alt reaches every shown track, Alt+Shift the selected ones too.
pub(crate) fn height_targets(s: &Session, m: egui::Modifiers, own: &[TrackId]) -> Vec<u64> {
    let extra = |t: &Track| if m.shift { header_selection::contains(&s.edit, t.id) } else { in_edit_window(s, t) };
    s.tracks.iter().filter(|t| own.contains(&t.id) || (m.alt && extra(t))).map(|t| t.id.0).collect()
}

/// How many folders this track sits in, for the name's indent (at most 6 shown).
pub(super) fn folder_depth(s: &Session, track: &Track) -> usize {
    let mut current = track.folder;
    let mut depth = 0;
    while let Some(folder) = current.and_then(|folder| s.track(folder))
        && depth < 6
    {
        depth += 1;
        current = folder.folder;
    }
    depth
}

/// Pro Tools' track-name click: Shift adds the tracks up to the nearest selected one, Cmd/Ctrl adds or removes one.
pub(crate) fn click_track(app: &mut SoundApp, id: TrackId, mods: egui::Modifiers, shown: impl Fn(&Session, &Track) -> bool) {
    let s = app.engine.session();
    let order: Vec<TrackId> = s.tracks.iter().filter(|t| shown(s, t)).map(|t| t.id).collect();
    let row = |t: &TrackId| order.iter().position(|o| o == t);
    let mut tracks = header_selection::tracks(s);
    if mods.command {
        if tracks.contains(&id) {
            tracks.retain(|t| *t != id);
        } else {
            tracks.push(id);
        }
    } else if mods.shift
        && let Some(a) = row(&id)
        && let Some(b) = tracks.iter().filter_map(row).min_by_key(|b| b.abs_diff(a))
    {
        let span = order.get(a.min(b)..=a.max(b)).unwrap_or_default();
        tracks.extend(span.iter().filter(|t| !tracks.contains(t)).copied().collect::<Vec<_>>());
    } else {
        tracks = vec![id];
    }
    let ids: Vec<u64> = tracks.iter().map(|t| t.0).collect();
    let _ = app.run("track.select_headers", json!({"tracks": ids}));
}

// ---- track rows ------------------------------------------------------------------------------

pub(super) struct TrackRows<'a> {
    pub tl: Rect,
    pub cols: &'a [Column],
    pub grid: &'a GridLines,
    pub monitored: Option<&'a Session>,
}

/// Draw one track with grid and automation playback values shared across lanes in this frame.
pub(super) fn track_row(app: &mut SoundApp, ui: &mut Ui, id: TrackId, row: Rect, rows: &TrackRows<'_>) {
    let TrackRows { tl, cols, grid, monitored } = *rows;
    let t = Tokens::current();
    let s = app.engine.session_arc();
    let Some(track) = s.track(id) else { return };
    let selected = header_selection::contains(&s.edit, id);
    let head_w = tl.min.x - row.min.x - cols.iter().map(|c| c.3).sum::<f32>();
    let head = Rect::from_min_max(row.min, pos2(row.min.x + head_w, row.max.y));
    let tint = crate::theme::strip_tint_color(track.color, app.ui.track_tint_brightness, app.ui.track_tint_saturation);
    let (head_bg, _) = crate::theme::edit_track_backgrounds(&t, tint, selected, app.ui.track_tint);
    let (_, lane_bg) = crate::theme::edit_track_backgrounds(&t, tint, s.edit.selected_tracks.contains(&id), app.ui.track_tint);
    let mut x = head.max.x;
    for &(col, _, _, w) in cols {
        header_column(app, ui, track, col, Rect::from_min_size(pos2(x, row.min.y), vec2(w, row.height())), head_bg);
        x += w;
    }
    let main_h = track.height.points();
    let lane = lane_rect(track, row, tl);
    ui.painter().rect_filled(head, 0.0, head_bg);
    ui.painter().rect_filled(Rect::from_min_size(head.min, vec2(STRIP_W, head.height())), 0.0, rgb(track.color));
    ui.painter().line_segment([pos2(head.min.x, row.max.y + 0.5), pos2(tl.max.x, row.max.y + 0.5)], Stroke::new(1.0, t.border));
    ui.painter().hline(head.min.x + STRIP_W..=head.max.x, head.min.y + 0.5, Stroke::new(1.0, t.edge_light));
    track_header(app, ui, track, head, selected, head_bg);
    // Lane.
    ui.painter().vline(tl.min.x - 0.5, row.y_range(), Stroke::new(1.0, t.border));
    let painter = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
    painter.rect_filled(lane, 0.0, lane_bg);
    let s = app.engine.session_arc();
    // Shown grid lines go over the clips; otherwise the bar lines stay behind them.
    if !s.edit.grid_lines {
        grid.draw(&painter, lane);
    }
    let view = Range::new(sample_at(&s, tl, tl.min.x), sample_at(&s, tl, tl.max.x));
    let auto_view = AutoParam::parse(&track.view);
    let composite = track.view == VOLUME_COMPOSITE_VIEW;
    let sorted = track.clips().is_sorted_by_key(|c| c.start);
    let cut_of = clip_cuts(track.clips());
    for clip in track.clips() {
        if !clip.range().overlaps(&view) {
            continue;
        }
        draw_clip(&ClipLane { app, painter: &painter, s: &s, track, sorted, tl, lane }, clip, cut_of(clip), composite || auto_view.is_some());
    }
    if track.is_folder() && !track.folder_open {
        let position = app.engine.transport.position;
        let playing = app.engine.transport.playing;
        let activity: Vec<(TrackId, bool)> = ops::folder_overview_tracks(&s, track.id)
            .map(|member| {
                let audio = app.meter_snapshot.tracks.get(&member.id).is_some_and(|meter| meter.peak.iter().any(|peak| *peak > 1e-4));
                let midi = matches!(member.kind, TrackKind::Midi | TrackKind::Instrument)
                    && playing
                    && member.clips().iter().any(|clip| {
                        if !clip.range().contains(position) {
                            return false;
                        }
                        let tick = s.tempo.samples_to_ticks(position - clip.start, s.sample_rate);
                        match &clip.content {
                            soundcraft_model::ClipContent::Midi { sequence } => {
                                sequence.notes.iter().any(|note| !note.muted && note.start <= tick && tick < note.start.saturating_add(note.length))
                            }
                            _ => false,
                        }
                    });
                (member.id, audio || midi)
            })
            .collect();
        draw_folder_overview(ui, &painter, &s, track, lane, tl, view, &activity);
    }
    draw_live_take(app, &painter, &s, track, tl, lane);
    crate::video_track::draw_lane(app, &painter, &s, track, tl, lane);
    if s.edit.grid_lines {
        grid.draw(&painter, lane);
    }
    if !composite {
        if let Some(p) = &auto_view {
            draw_automation(&painter, &s, track, p, tl, lane);
        }
        if track.kind == TrackKind::Master || track.kind == TrackKind::Aux || track.kind == TrackKind::Vca {
            let p = auto_view.unwrap_or(AutoParam::Volume);
            draw_automation(&painter, &s, track, &p, tl, lane);
        }
        if let Some(super::Gesture::PencilPattern(pattern)) = &app.gesture
            && pattern.track == track.id
            && !pattern.points.is_empty()
        {
            draw_pencil_pattern(&painter, &s, track, pattern, tl, lane);
        }
    }
    // Selection highlight on this track.
    let sel = s.edit.selection;
    if selected && !sel.is_empty() {
        let x0 = x_of(&s, tl, sel.start).max(lane.min.x);
        let x1 = x_of(&s, tl, sel.end).min(lane.max.x);
        if x1 > x0 {
            painter.rect_filled(Rect::from_min_max(pos2(x0, lane.min.y), pos2(x1, lane.max.y)), 0.0, t.selection);
        }
    }
    if track.view == ELASTIC_ANALYSIS_VIEW {
        for clip in track.clips().iter().filter(|clip| clip.range().overlaps(&view)) {
            super::elastic_analysis::draw(&painter, &s, tl, lane, clip);
        }
    }
    let strip = crate::dialogs::strip_silence_rectangles(app, ui.ctx());
    if let Some((_, ranges)) = strip.iter().find(|(t, _)| *t == id) {
        draw_strip_silence(&painter, &s, tl, lane, ranges);
    }
    if composite {
        // The live monitor contains the active trim while the fader is being ridden.
        let playback = monitored.unwrap_or(&s);
        let live_track = playback.track(id).unwrap_or(track);
        let value = draw_volume_composite(&painter, playback, live_track, tl, lane, app.position());
        composite_interaction(app, ui, track, lane, tl, value);
    } else {
        lane_interaction(app, ui, track, lane, tl);
    }
    if track.view == "playlists" {
        playlist_lanes(app, ui, track, row, main_h, tl);
    }
}

/// Project the editable time spans onto the collapsed folder lane, one band per member.
#[cfg(test)]
mod folder_activity_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{Clip, SourceId};

    #[test]
    fn collapsed_basic_folder_shows_audio_and_midi_activity_from_its_children() {
        let mut session = Session::default();
        let audio = session.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Dialogue"));
        let midi = session.add_track(TrackKind::Midi, soundcraft_model::ChannelFormat::Mono, Some("Keys"));
        let rest = session.add_track(TrackKind::Midi, soundcraft_model::ChannelFormat::Mono, Some("Rest"));
        let audio_clip = Clip::audio(session.new_clip_id(), "Line", SourceId(1), 0, 0, 48_000);
        let midi_note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let midi_clip =
            Clip::midi(session.new_clip_id(), "Riff", 0, 48_000, soundcraft_midi::Sequence { notes: vec![midi_note], ..Default::default() });
        session.track_mut(audio).unwrap().playlist_mut().unwrap().clips.push(audio_clip);
        session.track_mut(midi).unwrap().playlist_mut().unwrap().clips.push(midi_clip);
        let rest_clip = Clip::midi(session.new_clip_id(), "Silence", 0, 48_000, soundcraft_midi::Sequence::default());
        session.track_mut(rest).unwrap().playlist_mut().unwrap().clips.push(rest_clip);
        let mut engine = soundcraft_engine::Engine::new(session);
        engine.execute("edit.select", &json!({"tracks": [audio, midi, rest]})).unwrap();
        let created = engine.execute("track.move_to_new_basic_folder", &json!({"name": "Music"})).unwrap();
        let folder = TrackId(created["folder"].as_u64().unwrap());
        engine.execute("track.folder_toggle", &json!({"track": folder.0, "open": false})).unwrap();
        assert_eq!(engine.session().track(audio).unwrap().mixer.output, soundcraft_model::Route::Main);
        assert_eq!(engine.session().track(midi).unwrap().mixer.output, soundcraft_model::Route::Main);
        engine.transport.playing = true;
        engine.transport.position = 0;
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder().with_size(vec2(1_400.0, 900.0)).with_context_setup(crate::framework::install_headless).build_ui_state(
            |ui, app: &mut SoundApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(4);
        h.state_mut().meter_snapshot.tracks.entry(audio).or_default().peak = [0.5, 0.5];
        h.run_steps(2);
        assert!(h.query_by_label("Clip overview for Music — active: Dialogue, Keys").is_some(), "both child meters light the collapsed folder");
        h.state_mut().meter_snapshot.tracks.get_mut(&audio).unwrap().peak = [0.0, 0.0];
        h.run_steps(2);
        assert!(h.query_by_label("Clip overview for Music — active: Keys").is_some(), "the MIDI child keeps its own activity while audio is silent");
        h.state_mut().engine.transport.playing = false;
        h.run_steps(2);
        assert!(h.query_by_label("Clip overview for Music").is_some(), "silence clears both activity indications");
    }
}

fn draw_folder_overview(
    ui: &mut Ui,
    painter: &egui::Painter,
    s: &Session,
    folder: &Track,
    lane: Rect,
    tl: Rect,
    view: Range,
    activity: &[(TrackId, bool)],
) {
    let members: Vec<_> = ops::folder_overview_tracks(s, folder.id).filter(|track| !track.clips().is_empty()).collect();
    if members.is_empty() {
        return;
    }
    let response = ui.interact(lane, ui.scope_id().with(("folder_overview", folder.id.0)), Sense::hover());
    let active: Vec<_> =
        members.iter().filter(|track| activity.iter().any(|(id, on)| *id == track.id && *on)).map(|track| track.name.clone()).collect();
    let name = if active.is_empty() {
        crate::localized_format!("Clip overview for {}", folder.name)
    } else {
        crate::localized_format!("Clip overview for {} — active: {}", folder.name, active.join(", "))
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, ui.is_enabled(), &name));
    let height = (lane.height() - 4.0).max(1.0) / members.len() as f32;
    let t = Tokens::current();
    for (index, track) in members.into_iter().enumerate() {
        let y = lane.min.y + 2.0 + index as f32 * height;
        let on = activity.iter().any(|(id, on)| *id == track.id && *on);
        let indicator = Rect::from_min_max(pos2(lane.min.x + 1.0, y), pos2(lane.min.x + 4.0, y + (height - 1.0).max(1.0)));
        painter.rect_filled(indicator, 1.0, if on { t.mode_on } else { t.border });
        for clip in track.clips().iter().filter(|clip| clip.range().overlaps(&view)) {
            let left = x_of(s, tl, clip.start).max(lane.min.x + 5.0);
            let right = x_of(s, tl, clip.end()).min(lane.max.x);
            let rect = Rect::from_min_max(pos2(left, y), pos2(right.max(left + 1.0), y + (height - 1.0).max(1.0)));
            painter.rect_filled(rect, 1.0, rgb(clip.color.unwrap_or(track.color)));
        }
    }
}

struct AlternateClipDrag {
    track: TrackId,
    playlist: usize,
    clip: ClipId,
    grab_offset: Samples,
}

/// Alternate playlist lanes promote on click and transfer clips on drag.
fn playlist_lanes(app: &mut SoundApp, ui: &mut Ui, track: &Track, row: Rect, main_h: f32, tl: Rect) {
    let t = Tokens::current();
    let s = app.engine.session_arc();
    let mut y = row.min.y + main_h;
    for (i, pl) in track.playlists.iter().enumerate() {
        if !app.playlist_visibility.lane_is_shown(track, i, s.edit.selection) {
            continue;
        }
        let height = playlist_lane::height(&s.edit, track.id, i);
        let lane = Rect::from_min_max(pos2(tl.min.x, y), pos2(tl.max.x, y + height));
        let head = Rect::from_min_max(pos2(row.min.x + 12.0, y), pos2(tl.min.x, y + height));
        ui.painter().rect_filled(lane, 0.0, t.playlist_lane);
        let header = ui.interact(head, ui.scope_id().with(("pl_lane_header", track.id, i)), Sense::hover());
        header.widget_info(|| {
            let label = crate::localized_format!("Playlist lane {}", pl.name);
            egui::WidgetInfo::labeled(egui::Role::Group, ui.is_enabled(), label)
        });
        let name_rect = playlist_audition_control(app, ui, track, i, head).map_or(head, |button| head.with_max_x(button.min.x - 4.0));
        ui.painter().with_clip_rect(name_rect.intersect(ui.clip_rect())).text(
            pos2(head.min.x + 4.0, head.center().y),
            Align2::LEFT_CENTER,
            &pl.name,
            regular(10.5),
            t.text_dim,
        );
        let painter = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
        let sorted = track.clips().is_sorted_by_key(|c| c.start);
        let view = Range::new(sample_at(&s, tl, tl.min.x), sample_at(&s, tl, tl.max.x));
        let cut_of = clip_cuts(&pl.clips);
        for c in pl.clips.iter().filter(|c| c.range().overlaps(&view)) {
            draw_clip(&ClipLane { app, painter: &painter, s: &s, track, sorted, tl, lane }, c, cut_of(c), false);
        }
        let resp = ui.interact(lane, ui.scope_id().with(("pl_lane", track.id.0, i)), Sense::click_and_drag());
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
            && lane.contains(origin)
        {
            let at = sample_at(&s, tl, origin.x);
            if let Some(clip) = pl.clip_at(at).filter(|clip| !ops::locked(clip)) {
                resp.dnd_set_drag_payload(AlternateClipDrag { track: track.id, playlist: i, clip: clip.id, grab_offset: at - clip.start });
            }
        }
        if resp.dnd_hover_payload::<AlternateClipDrag>().is_some() {
            painter.rect_stroke(lane, 0.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
        }
        if let Some(drag) = resp.dnd_release_payload::<AlternateClipDrag>()
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
        {
            let at = sample_at(&s, tl, pointer.x).saturating_sub(drag.grab_offset).max(0);
            let at = drag_snap_excluding(&s, at, ui.input(|input| input.modifiers.command), &[drag.clip]).max(0);
            let _ = app.run(
                "track.playlist_move_clip",
                json!({"track": drag.track, "playlist": drag.playlist, "clip": drag.clip, "to_track": track.id, "to_playlist": i, "at": at}),
            );
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let at = sample_at(&s, tl, p.x);
            let sel = s.edit.selection;
            let range = if !sel.is_empty() && sel.contains(at) {
                Some((sel.start, sel.end))
            } else {
                pl.clips.iter().find(|c| c.range().contains(at)).map(|c| (c.start, c.end()))
            };
            if let Some((a, b)) = range {
                let _ = app.run("track.playlist_promote", json!({"track": track.id.0, "playlist": i, "start": a, "end": b}));
            }
        }
        resp.on_hover_text(crate::localization::text("Click a take to promote it. Drag a clip within or between alternate lanes to move it."));
        resize_alternate_lane(app, ui, track, i, head, height);
        y += height;
    }
}

fn resize_alternate_lane(app: &mut SoundApp, ui: &mut Ui, track: &Track, index: usize, header: Rect, height: f32) {
    let x = header.center().x;
    let handle = Rect::from_min_max(pos2(x - 18.0, header.max.y - 7.0), pos2(x + 18.0, header.max.y));
    let response = ui
        .interact(handle, ui.scope_id().with(("alternate_height", track.id, index)), Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::ResizeVertical);
    let label = crate::localized_format!("Lane height for {}", track.playlists[index].name);
    response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), f64::from(height), &label));
    let color = if response.hovered() || response.dragged() || response.has_focus() { Tokens::current().accent } else { Tokens::current().text_dim };
    ui.painter().hline(handle.center().x - 9.0..=handle.center().x + 9.0, handle.center().y, Stroke::new(1.0, color));
    let delta = if response.has_focus() {
        ui.input_mut(|input| {
            let down = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
            let up = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
            4.0 * f32::from(i8::from(down) - i8::from(up))
        })
    } else {
        0.0
    } + response.drag_delta().y;
    if delta != 0.0 {
        let _ = app.run("track.playlist_lane_height", json!({"track": track.id, "index": index, "height": height + delta}));
    }
}

fn playlist_audition_control(app: &mut SoundApp, ui: &mut Ui, track: &Track, playlist: usize, head: Rect) -> Option<Rect> {
    if track.kind != TrackKind::Audio {
        return None;
    }
    let active = app.engine.auditioning_playlist(track.id, playlist);
    let name = &track.playlists[playlist].name;
    let label =
        if active { crate::localized_format!("Stop auditioning playlist {}", name) } else { crate::localized_format!("Audition playlist {}", name) };
    let bounds = Rect::from_center_size(pos2(head.max.x - 16.0, head.center().y), vec2(22.0, 20.0));
    if ui.put(bounds, egui::Button::new(if active { "■" } else { "▶" }).selected(active)).accessible_name(&label).on_hover_text(&label).clicked()
    {
        let _ = app.run("track.playlist_audition", json!({"track": track.id, "playlist": playlist}));
    }
    Some(bounds)
}

pub(super) fn view_label(track: &Track, view: &str, label: Option<&str>, compact: bool) -> String {
    if view == VOLUME_COMPOSITE_VIEW {
        return crate::localization::text("Volume Composite").to_owned();
    }
    let label = if view == ELASTIC_ANALYSIS_VIEW {
        Some("Elastic Analysis")
    } else if track.kind == TrackKind::Video {
        label.or(match view {
            "waveform" => Some("Frames"),
            "blocks" => Some("Blocks"),
            _ => None,
        })
    } else {
        label
    };
    let param = AutoParam::parse(view);
    let label = label.or_else(|| param.as_ref().and_then(soundcraft_model::surround_automation::SurroundLane::from_param).map(|lane| lane.label()));
    let label = label.map_or_else(|| param.as_ref().map_or_else(|| view.to_string(), AutoParam::label), str::to_string);
    let label = crate::localization::text(&label);
    if param.as_ref().and_then(|p| track.lane(p)).is_some_and(|lane| !lane.points.is_empty()) {
        if compact { format!("• {label}") } else { crate::localized_format!("{} • Contains automation", label) }
    } else {
        label.to_owned()
    }
}

pub(super) fn view_menu(app: &mut SoundApp, ui: &mut Ui, track: &Track) {
    let id = track.id.0;
    let mut opts: Vec<&str> = Vec::new();
    if track.kind == TrackKind::Video {
        opts.extend(["waveform", "blocks"]);
    } else if track.kind.is_midi() {
        opts.extend(["notes", "regions", "blocks"]);
    } else if track.kind.has_playlist() {
        opts.extend(["waveform", "blocks", "clip_gain", "playlists"]);
    }
    if track.kind == TrackKind::Audio {
        opts.push(ELASTIC_ANALYSIS_VIEW);
    }
    opts.extend(["volume", "pan"]);
    if track.mixer.pan.len() > 1 {
        opts.push("pan2");
    }
    opts.push("mute");
    if track.kind.is_audio_path() && crate::mix_window::surround_panned(app, track) {
        opts.extend(soundcraft_model::surround_automation::SurroundLane::ALL.map(|lane| lane.id()));
    }
    if track_has_volume_trim(track) {
        opts.push(VOLUME_COMPOSITE_VIEW);
    }
    for o in opts {
        if ui.selectable_label(track.view == o, view_label(track, o, None, false)).clicked() {
            let _ = app.run("track.view", json!({"track": id, "view": o}));
        }
    }
    if let Some(param) = soundcraft_model::shown_automation(track) {
        use soundcraft_model::{
            AutomationLaneAccess::{Read, Write},
            automation_lane_enabled,
        };
        let edit = &app.engine.session().edit;
        let mut read = automation_lane_enabled(edit, Read, track.id, &param);
        let mut write = automation_lane_enabled(edit, Write, track.id, &param);
        let param_id = super::automation::automation_id(&param);
        ui.separator();
        if ui.checkbox(&mut read, crate::localization::text("Read Lane Automation")).changed() {
            let _ = app.run("automation.lane_state", json!({"track": track.id, "param": param_id, "read": read}));
        }
        if ui.checkbox(&mut write, crate::localization::text("Write Lane Automation")).changed() {
            let _ = app.run("automation.lane_state", json!({"track": track.id, "param": param_id, "write": write}));
        }
    }
    for (slot, ins) in track.mixer.inserts.iter().enumerate() {
        let Some(ins) = ins else { continue };
        let Some(info) = soundcraft_dsp::plugin_info(&ins.plugin) else { continue };
        ui.menu_button(info.name, |ui| {
            for p in info.params {
                let v = format!("plugin:{}:{}", (b'a' + slot as u8) as char, p.id);
                if ui.selectable_label(track.view == v, view_label(track, &v, Some(p.name), false)).clicked() {
                    let _ = app.run("track.view", json!({"track": id, "view": v}));
                }
            }
        });
    }
}

pub(crate) fn batch_rename_track_item(app: &mut SoundApp, ui: &mut Ui, id: TrackId) {
    let selected = app.engine.header_tracks();
    if selected.len() > 1 && selected.contains(&id) && ui.button(crate::localization::text("Batch Rename…")).clicked() {
        let _ = app.dialogs.open_for_command(&app.engine, "track.rename_batch");
        ui.close();
    }
}

pub(crate) fn playlist_selection_filter_item(app: &mut SoundApp, ui: &mut Ui, track: &Track) {
    if track.view != "playlists" || track.playlists.len() < 2 {
        return;
    }
    let mut filtered = app.playlist_visibility.filters_selection(track.id);
    let enabled = filtered || !app.engine.session().edit.selection.is_empty();
    let label = crate::localization::text("Show Only Alternate Lanes with Clips in Selection");
    if ui
        .add_enabled(enabled, egui::Checkbox::new(&mut filtered, label))
        .on_disabled_hover_text(crate::localization::text("Select a time range to filter alternate lanes"))
        .changed()
    {
        app.playlist_visibility.set_selection_filter(track.id, filtered);
    }
}

fn track_picture_lock(app: &mut SoundApp, ui: &mut Ui, track: &Track) {
    if track.kind != TrackKind::Video {
        return;
    }
    let mut locked = soundcraft_engine::cmd::video_edit_locked(app.engine.session(), track.id);
    if crate::widgets::checkbox(ui, &mut locked, crate::localization::text("Lock Picture Edits")).changed() {
        let _ = app.run("video.track_edit_lock", json!({"track": track.id, "value": locked}));
        ui.close();
    }
}

/// Playlist operations for an audio take selection, kept out of the large track menu.
fn matching_take_menu(app: &mut SoundApp, ui: &mut Ui) {
    let selected =
        app.engine.session().edit.selected_clips.iter().any(|clip| app.engine.session().find_clip(*clip).is_some_and(|(_, clip)| clip.is_audio()));
    if !selected {
        return;
    }
    if ui.button(crate::localization::text("Split Matching Takes")).clicked() {
        let _ = app.run("track.split_matching_takes", json!({}));
        ui.close();
    }
    if ui.button(crate::localization::text("Expand Matching Takes")).clicked() {
        let _ = app.run("track.expand_matching_takes", json!({}));
        ui.close();
    }
}

pub(crate) fn track_context_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId) {
    let tid = id.0;
    let items = [
        ("Rename...", "ui.rename_track"),
        ("Duplicate...", "track.duplicate"),
        ("Make Inactive", "track.make_inactive"),
        ("Hide", "track.hide"),
        ("Delete", "track.delete"),
        ("Delete and Keep Playlists", "track.delete_keep_playlists"),
        ("Split into Mono", "track.split_into_mono"),
        ("Voice Off", "mix.voice_off"),
        ("Commit...", "track.commit"),
        ("Freeze", "track.freeze"),
        ("Move to New Folder...", "track.move_to_new_folder"),
        ("Move to New Basic Folder", "track.move_to_new_basic_folder"),
        ("Group...", "track.group"),
    ];
    let selection: Vec<u64> = {
        let selected = app.engine.header_tracks();
        if selected.contains(&id) { selected.iter().map(|track| track.0).collect() } else { vec![tid] }
    };
    batch_rename_track_item(app, ui, id);
    if let Some(track) = app.engine.session_arc().track(id) {
        playlist_selection_filter_item(app, ui, track);
        track_picture_lock(app, ui, track);
        let label = if track.pinned { crate::localization::text("Unpin Track") } else { crate::localization::text("Pin Track") };
        if ui.button(label).clicked() {
            let _ = app.run("track.pin", json!({"track": id, "value": !track.pinned}));
            ui.close();
        }
        if track.kind == TrackKind::Audio {
            let mut eligible = app.engine.session().edit.flag(&format!("mix.trackpunch_eligible.{}", id.0));
            if ui.checkbox(&mut eligible, crate::localization::text("Eligible for TrackPunch")).changed() {
                let _ = app.run("mix.trackpunch_eligible", json!({"tracks": selection, "value": eligible}));
            }
        }
        if track.kind == TrackKind::Audio {
            ui.menu_button(crate::localization::text("Monitor Levels"), |ui| {
                let read = |key: &str| app.engine.session().edit.values.get(&format!("{key}{}", id.0)).copied().unwrap_or(0.0) as f32;
                let mut playback = read("monitor.playback.");
                let mut record = read("monitor.record.");
                let mut linked = app.engine.session().edit.flag(&format!("monitor.link.{}", id.0));
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.label(crate::localization::text("Playback"));
                    changed |= ui.add(egui::DragValue::new(&mut playback).range(-144.0..=12.0).suffix(" dB")).changed();
                });
                ui.horizontal(|ui| {
                    ui.label(crate::localization::text("Recording"));
                    changed |= ui.add(egui::DragValue::new(&mut record).range(-144.0..=12.0).suffix(" dB")).changed();
                });
                changed |= ui.checkbox(&mut linked, crate::localization::text("Link Playback and Record")).changed();
                if changed {
                    let _ =
                        app.run("mix.monitor_level", json!({"tracks": selection, "playback_db": playback, "record_db": record, "linked": linked}));
                }
            });
        }
    }
    for (label, cmd) in items {
        if ui.button(label).clicked() {
            if cmd == "ui.rename_track" {
                let name = app.engine.session().track(id).map(|t| t.name.clone()).unwrap_or_default();
                app.dialogs.open_rename_track(id, &name);
            } else if cmd == "track.duplicate" {
                app.dialogs.open_duplicate_tracks(selection.iter().copied().map(TrackId).collect());
            } else if cmd == "track.delete"
                && app.dialogs.open_delete_folder_tracks(app.engine.session(), selection.iter().copied().map(TrackId).collect())
            {
                ui.close();
            } else {
                let _ = app.run(cmd, json!({"tracks": selection}));
            }
        }
    }
    matching_take_menu(app, ui);
    crate::menus::commit_automation_menu(app, ui, Some(&selection));
    crate::menus::commit_routing_menu(app, ui, Some(&selection));
    crate::menus::commit_precision_menu(app, ui, Some(&selection));
    if ui.add_enabled(selection.len() > 1, egui::Button::new(crate::localization::text("Commit Tracks Together"))).clicked() {
        let _ = app.run("track.commit", json!({"tracks": selection, "placement": "grouped"}));
        ui.close();
    }
    for (label, source_action) in [("Commit and Keep Source", "keep"), ("Commit and Deactivate Source", "inactive")] {
        if ui.button(crate::localization::text(label)).clicked() {
            let _ = app.run("track.commit", json!({"tracks": selection, "source_action": source_action}));
            ui.close();
        }
    }
    let selected = !app.engine.session().edit.selection.is_empty();
    if ui.add_enabled(selected, egui::Button::new(crate::localization::text("Commit Selection"))).clicked() {
        let _ = app.run("track.commit", json!({"tracks": selection, "selection": true}));
        ui.close();
    }
    if ui.button(crate::localization::text("Commit as Separate Clips")).clicked() {
        let _ = app.run("track.commit", json!({"tracks": selection, "preserve_clips": true}));
        ui.close();
    }
    if ui.button(crate::localization::text("Commit and Merge Overlapping Tails")).clicked() {
        let _ = app.run("track.commit", json!({"tracks": selection, "merge_tails": true}));
        ui.close();
    }
    if app.engine.session().track(id).is_some_and(|track| track.mixer.vca.is_some())
        && ui.button(crate::localization::text("Remove from VCA and Keep Automation")).clicked()
    {
        let _ = app.run("track.vca", json!({"tracks": selection, "vca": null, "preserve_automation": true}));
        ui.close();
    }
    if let Some(folder) = app.engine.session().track(id).filter(|track| track.is_folder()) {
        let open = !folder.folder_open;
        let labels = if open {
            ["Open Sibling Folders", "Open Folder and Nested Folders"]
        } else {
            ["Close Sibling Folders", "Close Folder and Nested Folders"]
        };
        for (label, scope) in labels.into_iter().zip(["siblings", "recursive"]) {
            if ui.button(crate::localization::text(label)).clicked() {
                let _ = app.run("track.folder_toggle", json!({"track": id, "open": open, "scope": scope}));
                ui.close();
            }
        }
    }
    if app.engine.session().track(id).is_some_and(|track| track.kind.is_midi()) {
        let mut expression = soundcraft_mix::midi_expression_enabled(app.engine.session(), id);
        if ui
            .checkbox(&mut expression, crate::localization::text("MIDI Polyphonic Expression"))
            .on_hover_text(crate::localization::text("Playback uses a compatible instrument and preserves expression on each MIDI channel."))
            .changed()
        {
            let _ = app.run("track.midi_expression", json!({"tracks": selection, "enabled": expression}));
        }
        let mut chase = soundcraft_mix::midi_note_chase_enabled(app.engine.session(), id);
        if ui.checkbox(&mut chase, crate::localization::text("Chase Held MIDI Notes")).changed() {
            let _ = app.run("track.midi_note_chase", json!({"tracks": selection, "enabled": chase}));
        }
    }
    let folders: Vec<(u64, String)> = app
        .engine
        .session()
        .tracks
        .iter()
        .filter(|track| track.is_folder() && !selection.contains(&track.id.0))
        .map(|track| (track.id.0, track.name.clone()))
        .collect();
    if !folders.is_empty() {
        ui.menu_button(crate::localization::text("Move to Folder"), |ui| {
            for (folder, name) in &folders {
                if ui.button(name).clicked() {
                    let _ = app.run("track.move_to_folder", json!({"tracks": selection, "folder": folder}));
                }
            }
        });
    }
    if app.engine.session().track(id).is_some_and(|track| track.folder.is_some()) {
        if ui.button(crate::localization::text("Select Sibling Tracks")).clicked() {
            let _ = app.run("track.select_siblings", json!({"track": id}));
            ui.close();
        }
        if ui.button(crate::localization::text("Remove from Folder")).clicked() {
            let _ = app.run("track.remove_from_folder", json!({"tracks": selection}));
        }
    }
    if app.engine.session().track(id).is_some_and(|track| track.kind.is_midi()) {
        let mut unpitched = app.engine.session().edit.track_unpitched(id);
        if ui
            .checkbox(&mut unpitched, crate::localization::text("Unpitched"))
            .on_hover_text(crate::localization::text("Exclude this track from key-change pitch edits"))
            .changed()
        {
            let _ = app.run("track.unpitched", json!({"track": tid, "unpitched": unpitched}));
        }
    }
    // Only the track clicked: the command has one target, and the selection stays as it is.
    if ui.button(crate::localization::text("Scroll Into View")).clicked() {
        let _ = app.run("view.scroll_into_view", json!({"track": id.0}));
    }
    ui.separator();
    ui.menu_button(crate::localization::text("Track Height"), |ui| {
        for h in TrackHeight::ALL {
            if ui.button(crate::localization::text(h.label())).clicked() {
                let own: Vec<TrackId> = selection.iter().map(|&t| TrackId(t)).collect();
                let tracks = height_targets(app.engine.session(), ui.input(|i| i.modifiers), &own);
                let _ = app.run("track.height", json!({"tracks": tracks, "height": h.label()}));
            }
        }
    });
    ui.menu_button(crate::localization::text("Track Color"), |ui| {
        for (i, c) in soundcraft_model::TRACK_COLORS.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(120.0, 14.0), Sense::click());
            ui.painter().rect_filled(r, 2.0, rgb(*c));
            if resp.clicked() {
                let _ = app.run("track.color", json!({"tracks": selection, "color": i}));
            }
        }
    });
}
