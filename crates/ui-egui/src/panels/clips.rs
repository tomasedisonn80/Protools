use super::{Align2, ClipId, Rect, Sense, SoundApp, SourceId, Tokens, Ui, bold, json, panel_header, pos2, regular, rgb, vec2, with_pending_offset};

/// A list selection made independently of the current timeline selection.
#[derive(Debug)]
pub(crate) struct ClipListSelection {
    edit_range: soundcraft_time::Range,
    edit_clips: Vec<ClipId>,
    edit_sources: Vec<SourceId>,
    clips: Vec<ClipId>,
    source: Option<SourceId>,
}

impl ClipListSelection {
    pub(crate) fn offline_targets(&self) -> (&[ClipId], Option<SourceId>) {
        (&self.clips, self.source)
    }

    fn from_edit(edit: &soundcraft_model::EditState) -> Self {
        Self {
            edit_range: edit.selection,
            edit_clips: edit.selected_clips.clone(),
            edit_sources: edit.selected_sources.clone(),
            clips: Vec::new(),
            source: None,
        }
    }

    fn reflects(&self, edit: &soundcraft_model::EditState) -> bool {
        self.edit_range == edit.selection && self.edit_clips == edit.selected_clips && self.edit_sources == edit.selected_sources
    }
}

fn selected_clips(app: &SoundApp) -> &[ClipId] {
    let edit = &app.engine.session().edit;
    app.clip_list_selection.as_ref().map_or(&edit.selected_clips, |list| &list.clips)
}

fn source_is_selected(app: &SoundApp, source: SourceId) -> bool {
    let edit = &app.engine.session().edit;
    app.clip_list_selection.as_ref().map_or_else(|| edit.selected_sources.contains(&source), |list| list.source == Some(source))
}

/// One row of the clip list: a whole file, or a clip on a track (positions in the session).
#[derive(Clone, Copy)]
enum ClipRow {
    Source(usize),
    Picture(usize),
    Clip { track: usize, clip: usize },
}

enum VisibleClipRow {
    Picture { source: SourceId, name: String },
    Standard { id: u64, name: String, whole: bool, color: [u8; 3], selected: bool },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ClipCategory {
    #[default]
    All,
    Files,
    EditedClips,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ClipSort {
    #[default]
    TrackOrder,
    TimelineStart,
    Name,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ClipListOptions {
    category: ClipCategory,
    sort: ClipSort,
    hide_video: bool,
}

/// Rows cached for one document revision, query, and display setting.
/// A drum edit can hold tens of thousands of clips.
#[derive(Clone)]
struct ClipRows {
    revision: u64,
    filter: String,
    options: ClipListOptions,
    rows: std::sync::Arc<Vec<ClipRow>>,
    captures: std::sync::Arc<Vec<soundcraft_model::Clip>>,
    groups: std::sync::Arc<Vec<(u64, String)>>,
}

fn clip_rows(s: &soundcraft_model::Session, needle: &str, options: ClipListOptions) -> Vec<ClipRow> {
    let shown = |name: &str| needle.is_empty() || name.to_lowercase().contains(needle);
    // Whole files first (bold), then clips on tracks.
    let sources = s
        .sources
        .iter()
        .enumerate()
        .filter(|(_, src)| options.category != ClipCategory::EditedClips && shown(&format!("{} ({}ch)", src.name, src.channels)))
        .map(|(i, _)| ClipRow::Source(i));
    let pictures = s
        .videos
        .iter()
        .enumerate()
        .filter(|(_, video)| !options.hide_video && options.category != ClipCategory::EditedClips && shown(&video.name))
        .map(|(index, _)| ClipRow::Picture(index));
    let clips = s.tracks.iter().enumerate().filter(|_| options.category != ClipCategory::Files).flat_map(|(track, tr)| {
        tr.clips()
            .iter()
            .enumerate()
            .filter(|(_, clip)| (!options.hide_video || !clip.is_video()) && shown(&clip.name))
            .map(move |(clip, _)| ClipRow::Clip { track, clip })
    });
    let mut rows: Vec<_> = sources.chain(pictures).chain(clips).collect();
    match options.sort {
        ClipSort::TrackOrder => {}
        ClipSort::TimelineStart => rows.sort_by_key(|row| match *row {
            ClipRow::Source(_) | ClipRow::Picture(_) => None,
            ClipRow::Clip { track, clip } => Some(s.tracks[track].clips()[clip].start),
        }),
        ClipSort::Name => rows.sort_by_cached_key(|row| match *row {
            ClipRow::Source(i) => (false, s.sources[i].name.to_lowercase()),
            ClipRow::Picture(i) => (false, s.videos[i].name.to_lowercase()),
            ClipRow::Clip { track, clip } => (true, s.tracks[track].clips()[clip].name.to_lowercase()),
        }),
    }
    rows
}

fn clip_list_menu(ui: &mut Ui, header: Rect) -> ClipListOptions {
    let key = egui::Id::unique("clip_list_options");
    let mut settings: ClipListOptions = ui.ctx().data(|data| data.get_temp(key)).unwrap_or_default();
    let options = Rect::from_center_size(pos2(header.max.x - 13.0, header.center().y), vec2(18.0, 18.0));
    let menu = crate::widgets::icon_button(
        &mut ui.new_child(egui::UiBuilder::new().max_rect(options)),
        options.size(),
        "triangle_down",
        settings != ClipListOptions::default(),
        "Clip List Options",
    );
    egui::Popup::menu(&menu).show(|ui| {
        for (kind, label) in
            [(ClipCategory::All, "All Clips and Files"), (ClipCategory::Files, "Whole Files Only"), (ClipCategory::EditedClips, "Edited Clips Only")]
        {
            if ui.selectable_value(&mut settings.category, kind, crate::localization::text(label)).clicked() {
                ui.close();
            }
        }
        if ui.checkbox(&mut settings.hide_video, crate::localization::text("Hide Video Clips")).changed() {
            ui.close();
        }
        ui.separator();
        for (sort, label) in
            [(ClipSort::TrackOrder, "Track Order"), (ClipSort::TimelineStart, "Sort by Timeline Start"), (ClipSort::Name, "Sort by Name")]
        {
            if ui.selectable_value(&mut settings.sort, sort, crate::localization::text(label)).clicked() {
                ui.close();
            }
        }
    });
    ui.ctx().data_mut(|data| data.insert_temp(key, settings));
    settings
}

/// Clips panel with a filter and a revision-cached list of audio sources and clips.
pub fn clip_list(app: &mut SoundApp, ui: &mut Ui) {
    // Timeline selections still update the list when the user next makes one.
    if app.ui.edit_selection_follows_clip_list || app.clip_list_selection.as_ref().is_some_and(|list| !list.reflects(&app.engine.session().edit)) {
        app.clip_list_selection = None;
    }
    let t = Tokens::current();
    let header = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 22.0));
    panel_header(ui, "CLIPS");
    let options = clip_list_menu(ui, header);
    let fkey = egui::Id::unique("clip_filter");
    let mut filter: String = ui.ctx().memory(|m| m.data.get_temp(fkey)).unwrap_or_default();
    let search = ui.add(egui::TextEdit::singleline(&mut filter).hint_text(crate::localization::text("🔍 Find clips")).desired_width(f32::INFINITY));
    crate::widgets::named_text_field(search, crate::localization::text("Find Clips"));
    ui.ctx().memory_mut(|m| m.data.insert_temp(fkey, filter.clone()));
    let needle = filter.to_lowercase();
    let rkey = egui::Id::unique("clip_rows");
    let revision = app.engine.revision;
    let cached =
        ui.ctx().memory(|m| m.data.get_temp::<ClipRows>(rkey)).filter(|c| c.revision == revision && c.filter == needle && c.options == options);
    let (rows, captures, groups) = match cached {
        Some(c) => (c.rows, c.captures, c.groups),
        None => {
            let rows = std::sync::Arc::new(clip_rows(app.engine.session(), &needle, options));
            let mut captures: Vec<_> = soundcraft_engine::captured_clips::list(app.engine.session())
                .filter(|clip| options.category != ClipCategory::Files && clip.name.to_lowercase().contains(&needle))
                .collect();
            if options.sort == ClipSort::Name {
                captures.sort_by_cached_key(|clip| clip.name.to_lowercase());
            } else {
                captures.sort_by_key(|clip| clip.id);
            }
            let captures = std::sync::Arc::new(captures);
            let mut groups: Vec<_> = soundcraft_engine::clip_group_file::reusable_groups(app.engine.session())
                .filter(|(_, name)| options.category != ClipCategory::Files && name.to_lowercase().contains(&needle))
                .collect();
            if options.sort == ClipSort::Name {
                groups.sort_by_cached_key(|(_, name)| name.to_lowercase());
            } else {
                groups.sort_by_key(|(id, _)| *id);
            }
            let groups = std::sync::Arc::new(groups);
            ui.ctx().memory_mut(|m| {
                m.data.insert_temp(
                    rkey,
                    ClipRows { revision, filter: needle, options, rows: rows.clone(), captures: captures.clone(), groups: groups.clone() },
                )
            });
            (rows, captures, groups)
        }
    };
    let row_h = 17.0;
    let clips_area = with_pending_offset(egui::ScrollArea::vertical().id_salt("clips_scroll"), ui, "clips_scroll");
    clips_area.auto_shrink([false, false]).show_rows(ui, row_h, rows.len() + captures.len() + groups.len(), |ui, shown| {
        if let Some(visible) = groups.get(shown.start..shown.end.min(groups.len())) {
            for (id, name) in visible {
                reusable_group_row(app, ui, *id, name, row_h);
            }
        }
        let shown = shown.start.saturating_sub(groups.len())..shown.end.saturating_sub(groups.len());
        if let Some(visible) = captures.get(shown.start..shown.end.min(captures.len())) {
            for clip in visible {
                captured_row(app, ui, clip, row_h);
            }
        }
        let shown = shown.start.saturating_sub(captures.len())..shown.end.saturating_sub(captures.len());
        // Only the rows in view: what they show is read now, before any of them acts on the session.
        let items: Vec<VisibleClipRow> = {
            let s = app.engine.session();
            rows.get(shown)
                .unwrap_or_default()
                .iter()
                .filter_map(|row| match *row {
                    ClipRow::Source(i) => s.sources.get(i).map(|src| VisibleClipRow::Standard {
                        id: src.id.0,
                        name: format!("{} ({}ch)", src.name, src.channels),
                        whole: true,
                        color: [150, 150, 150],
                        selected: source_is_selected(app, src.id),
                    }),
                    ClipRow::Picture(i) => s.videos.get(i).map(|video| VisibleClipRow::Picture { source: video.id, name: video.name.clone() }),
                    ClipRow::Clip { track, clip } => {
                        let tr = s.tracks.get(track)?;
                        let c = tr.clips().get(clip)?;
                        Some(VisibleClipRow::Standard {
                            id: c.id.0,
                            name: c.name.clone(),
                            whole: false,
                            color: c.color.unwrap_or(tr.color),
                            selected: selected_clips(app).contains(&c.id),
                        })
                    }
                })
                .collect()
        };
        for item in items {
            let (id, name, whole, color, selected) = match item {
                VisibleClipRow::Picture { source, name } => {
                    picture_file_row(app, ui, source, &name, row_h);
                    continue;
                }
                VisibleClipRow::Standard { id, name, whole, color, selected } => (id, name, whole, color, selected),
            };
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), if whole { Sense::click_and_drag() } else { Sense::click() });
            resp.widget_info(|| {
                let label = if whole {
                    crate::localized_format!("Whole file {name}", name = name)
                } else {
                    crate::localized_format!("Clip {name}", name = name)
                };
                egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
            });
            resp.context_menu(|ui| {
                if whole {
                    if ui.button(crate::localization::text("Place on New Track")).clicked() {
                        let _ = app.run("clip.place_source", json!({"source": id}));
                        ui.close();
                    }
                    let sel_track = app.engine.session().edit.selected_tracks.first().map(|t| t.0);
                    if let Some(t) = sel_track
                        && ui.button(crate::localization::text("Place on Selected Track")).clicked()
                    {
                        let _ = app.run("clip.place_source", json!({"source": id, "track": t}));
                        ui.close();
                    }
                    ui.separator();
                }
                source_items(app, ui, id, whole);
                if !whole {
                    clip_name_items(app, ui, ClipId(id), selected);
                }
                if ui.button(crate::localization::text("Clear…")).clicked() {
                    let (clips, sources) = if whole { (vec![], vec![SourceId(id)]) } else { (vec![ClipId(id)], vec![]) };
                    app.dialogs.open_clear(&app.engine, clips, sources);
                    ui.close();
                }
            });
            if whole {
                // Whole files drag onto tracks.
                resp.dnd_set_drag_payload(crate::DragSource(id));
                if resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
            }
            if selected {
                ui.painter().rect_filled(r, 0.0, t.row_selected);
            }
            ui.painter().rect_filled(Rect::from_min_size(pos2(r.min.x + 6.0, r.min.y + 4.0), vec2(9.0, 9.0)), 1.0, rgb(color));
            ui.painter().with_clip_rect(r).text(
                pos2(r.min.x + 22.0, r.center().y),
                Align2::LEFT_CENTER,
                &name,
                if whole { bold(11.0) } else { regular(11.0) },
                t.text,
            );
            if resp.clicked() {
                select_clip_list_row(app, id, whole, ui.input(|input| input.modifiers.command));
            }
        }
    });
}

fn picture_file_row(app: &mut SoundApp, ui: &mut Ui, source: SourceId, name: &str, height: f32) {
    let label = crate::localized_format!("{name} (picture)", name = name);
    let button = egui::Button::new(label).frame(false).sense(Sense::click_and_drag());
    let response = ui.add_sized(vec2(ui.available_width(), height), button);
    response.dnd_set_drag_payload(crate::state::DragPicture(source));
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    egui::Popup::menu(&response).show(|ui| {
        let session = app.engine.session();
        let target = session.edit.selected_tracks.iter().copied().find(|&track| {
            session.track(track).is_some_and(|t| t.kind == soundcraft_model::TrackKind::Video && t.playlist().is_some())
                && !soundcraft_engine::cmd::video_edit_locked(session, track)
        });
        let place = egui::Button::new(crate::localization::text("Place Picture at Edit Selection"));
        if ui.add_enabled(target.is_some(), place).clicked()
            && let Some(track) = target
        {
            let _ = app.run("video.place_source", json!({"source": source, "track": track}));
            ui.close();
        }
    });
}

fn reusable_group_row(app: &mut SoundApp, ui: &mut Ui, id: u64, name: &str, height: f32) {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), crate::localized_format!("Clip group {name}", name = name)));
    response.context_menu(|ui| {
        if ui.button(crate::localization::text("Place on New Tracks")).clicked() {
            let _ = app.run("clip.place_reusable_group", json!({"group": id}));
            ui.close();
        }
        if let Some(track) = app.engine.session().edit.selected_tracks.first().copied()
            && ui.button(crate::localization::text("Place on Selected Track")).clicked()
        {
            let _ = app.run("clip.place_reusable_group", json!({"group": id, "track": track}));
            ui.close();
        }
        if ui.button(crate::localization::text("Remove Reusable Clip Group")).clicked() {
            let _ = app.run("clip.remove_reusable_group", json!({"group": id}));
            ui.close();
        }
    });
    let theme = Tokens::current();
    ui.painter().rect_filled(Rect::from_min_size(pos2(row.min.x + 6.0, row.min.y + 4.0), vec2(9.0, 9.0)), 1.0, theme.accent);
    ui.painter().with_clip_rect(row).text(pos2(row.min.x + 22.0, row.center().y), Align2::LEFT_CENTER, name, bold(11.0), theme.text);
}

fn captured_row(app: &mut SoundApp, ui: &mut Ui, clip: &soundcraft_model::Clip, height: f32) {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    response.widget_info(|| {
        let name = &clip.name;
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), crate::localized_format!("Captured clip {name}", name = name))
    });
    let payload = crate::DragCapture { id: clip.id, midi: !clip.is_audio() };
    response.dnd_set_drag_payload(payload);
    response.context_menu(|ui| {
        let capture = clip.id.0;
        if ui.button(crate::localization::text("Place on New Track")).clicked() {
            let _ = app.run("clip.place_captured", json!({"capture": capture}));
            ui.close();
        }
        let session = app.engine.session();
        let selected = session.edit.selected_tracks.iter().find(|id| session.track(**id).is_some_and(|track| payload.accepts(track.kind)));
        if let Some(track) = selected.map(|id| id.0)
            && ui.button(crate::localization::text("Place on Selected Track")).clicked()
        {
            let _ = app.run("clip.place_captured", json!({"capture": capture, "track": track}));
            ui.close();
        }
        if ui.button(crate::localization::text("Clear Capture")).clicked() {
            let _ = app.run("clip.clear", json!({"clips": [capture]}));
            ui.close();
        }
    });
    let theme = Tokens::current();
    ui.painter().rect_filled(Rect::from_min_size(pos2(row.min.x + 6.0, row.min.y + 4.0), vec2(9.0, 9.0)), 1.0, theme.accent);
    ui.painter().with_clip_rect(row).text(pos2(row.min.x + 22.0, row.center().y), Align2::LEFT_CENTER, &clip.name, regular(11.0), theme.text);
}

fn clip_name_items(app: &mut SoundApp, ui: &mut Ui, id: ClipId, selected: bool) {
    let target_clips = |app: &SoundApp| if selected { selected_clips(app).to_vec() } else { vec![id] };
    let audio = app.engine.session().find_clip(id).is_some_and(|(_, clip)| clip.is_audio());
    if app.engine.session().find_clip(id).is_some_and(|(_, clip)| clip.is_video())
        && ui.button(crate::localization::text("Extract Movie Audio at Clip")).clicked()
    {
        let _ = app.run("video.extract_audio", json!({"clip": id}));
        ui.close();
    }
    if audio && ui.button(crate::localization::text("Batch Rename…")).clicked() {
        let clips = target_clips(app);
        app.dialogs.open_batch_rename(&app.engine, clips);
        ui.close();
    }
    if ui.button(crate::localization::text("Auto Rename…")).clicked() {
        let clips = target_clips(app);
        app.dialogs.open_auto_rename(&app.engine, clips);
        ui.close();
    }
    if audio && ui.button(crate::localization::text("Replace with Field Recorder Channel…")).clicked() {
        app.dialogs.open_field_recorder_match(&app.engine, id);
        ui.close();
    }
}

fn select_clip_list_row(app: &mut SoundApp, id: u64, whole: bool, additive: bool) {
    let mut clips = if additive && !whole { selected_clips(app).to_vec() } else { Vec::new() };
    if !whole {
        let id = ClipId(id);
        if let Some(index) = clips.iter().position(|clip| *clip == id) {
            clips.remove(index);
        } else {
            clips.push(id);
        }
    }
    if app.ui.edit_selection_follows_clip_list {
        let params = if whole { json!({"sources": [id]}) } else { json!({"clips": clips}) };
        let _ = app.run("edit.select", params);
    } else {
        let list = app.clip_list_selection.get_or_insert_with(|| ClipListSelection::from_edit(&app.engine.session().edit));
        list.clips = clips;
        list.source = whole.then_some(SourceId(id));
    }
}

fn audio_row_source(s: &soundcraft_model::Session, id: u64, whole: bool) -> Option<SourceId> {
    if whole {
        return Some(SourceId(id));
    }
    let (_, clip) = s.find_clip(ClipId(id))?;
    if clip.is_audio() { clip.source() } else { None }
}

fn source_items(app: &mut SoundApp, ui: &mut Ui, id: u64, whole: bool) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let Some(source) = audio_row_source(app.engine.session(), id, whole) else { return };
    if ui.button(crate::localization::text("Source Properties…")).clicked() {
        app.dialogs.open_source_properties(&app.engine, ui.ctx(), source, (!whole).then_some(ClipId(id)));
        ui.close();
    }
    if ui.button(crate::localization::text("Reveal Source in Workspace")).clicked() {
        if let Err(error) = super::windows::reveal_source_folder(app, ui.ctx(), source) {
            app.ui.status = crate::localization::error_text(&error);
        }
        ui.close();
    }
    let offline = !app.engine.session().pool.contains(source);
    if offline && ui.button(crate::localization::text("Find Missing Audio…")).clicked() {
        app.dialogs.open_missing_audio_finder(&app.engine, Some(source));
        ui.close();
    }
    if !offline
        && soundcraft_engine::io::has_audio_identity(app.engine.session(), source)
        && ui.button(crate::localization::text("Relink Audio by Identity…")).clicked()
    {
        app.dialogs.open_relink_audio(&app.engine, source);
        ui.close();
    } else if soundcraft_engine::io::can_substitute_audio(app.engine.session(), source)
        && ui.button(crate::localization::text("Substitute Missing Audio…")).clicked()
    {
        app.dialogs.open_audio_substitute(&app.engine, source);
        ui.close();
    }
    if soundcraft_engine::io::can_collect_audio_source(&app.engine, source)
        && ui.button(crate::localization::text("Copy Audio Source into Project")).clicked()
    {
        if app.run("file.collect_audio_source", json!({"source": source})).is_ok() {
            app.ui.status = crate::localization::text("Audio collected. Save the session to keep the new link.").into();
        }
        ui.close();
    }
    audition_items(app, ui, source);
}

fn audition_items(app: &SoundApp, ui: &mut Ui, source: SourceId) {
    let Some(player) = app.player.as_ref().filter(|player| !player.silent) else { return };
    let Some(audio) = app.engine.session().pool.get(source) else { return };
    ui.menu_button(crate::localization::text("Audition Channel"), |ui| {
        for channel in 0..audio.buffer.channels.len() {
            if ui.button(crate::localized_format!("Channel {}", channel + 1)).clicked() {
                player.audition_channel(source, channel);
                ui.close();
            }
        }
    });
    if ui.button(crate::localization::text("Stop Audition")).clicked() {
        player.stop_audition();
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

    struct TestFolder(std::path::PathBuf);

    impl TestFolder {
        fn new(prefix: &str) -> Self {
            Self(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), prefix).unwrap())
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open_clip_context_menu(h: &mut Harness<'_, SoundApp>, label: &str) {
        h.get_by_label(label).click_secondary();
        // The popup gets its final layout and accessibility nodes on subsequent frames.
        h.run_steps(3);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn extracting_from_the_video_clip_menu_creates_audio_at_the_trimmed_edit() {
        let folder = TestFolder::new("sc-clip-list-movie-audio");
        let path = folder.0.join("Location.mov");
        std::fs::write(&path, soundcraft_video::synth::mjpeg_pcm_mov(8).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        let imported = engine.execute("file.import_video", &json!({"path": path,"import_audio": false})).unwrap();
        let picture = ClipId(imported["video"]["clip"].as_u64().unwrap());
        engine.execute("edit.trim_clip", &json!({"clip":picture,"start":6_137,"end":14_200})).unwrap();
        engine.execute("edit.move_clips", &json!({"clip":picture,"to":37_022})).unwrap();
        let expected = engine.session().find_clip(picture).unwrap().1.clone();
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(install_clip_list_test_context)
            .with_size(vec2(800.0, 600.0))
            .build_ui_state(|ui, app| clip_list(app, ui), app);
        h.run_steps(3);
        open_clip_context_menu(&mut h, "Clip Location");
        h.get_by_label("Extract Movie Audio at Clip").click();
        h.run_steps(3);
        let s = h.state().engine.session();
        let track = s.tracks.iter().find(|t| t.kind == TrackKind::Audio).unwrap();
        let audio = &track.clips()[0];
        assert_eq!(audio.range(), expected.range());
        assert_eq!(s.find_clip(picture).unwrap().1, &expected);
    }

    fn install_clip_list_test_context(ctx: &egui::Context) {
        crate::framework::install_headless(ctx);
        crate::fonts::install(ctx, false);
    }

    #[test]
    fn capture_dialog_keeps_the_original_clip_and_places_the_saved_middle_range() {
        let folder = TestFolder::new("soundcraft-captured-clip");
        let mut engine = soundcraft_engine::Engine::default();
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let samples = (0..2_048).map(|index| ((index % 31) as f32 - 15.0) / 64.0).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![samples] };
        let source = soundcraft_engine::io::add_source(session, "Dialogue", audio, None, soundcraft_model::FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Original", source, 100, 200, 900);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip.clone());
        engine.execute("edit.select", &json!({"tracks": [track], "start": 400, "end": 700})).unwrap();
        let expected = soundcraft_mix::render_clips(engine.session(), track, soundcraft_time::Range::new(400, 700));
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        crate::menus::invoke_menu(&mut app, "clip.capture", "Clip > Capture...");
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(800.0, 600.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                crate::dialogs::show(app, &ui.ctx().clone());
            },
            app,
        );
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Name").click();
        h.event(egui::Event::Text("Line pickup".into()));
        h.run_steps(3);
        h.get_by_label("Capture").click();
        h.run_steps(3);
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), std::slice::from_ref(&clip));
        assert_eq!(soundcraft_engine::captured_clips::list(h.state().engine.session()).count(), 1);

        h.state_mut().run("edit.select", json!({"tracks": [track], "start": 2_000})).unwrap();
        open_clip_context_menu(&mut h, "Captured clip Line pickup");
        h.get_by_label("Place on Selected Track").click();
        h.run_steps(3);
        let engine = &mut h.state_mut().engine;
        let session = engine.session();
        let placed = &session.track(track).unwrap().clips()[1];
        assert_eq!(session.find_clip(clip.id).unwrap().1, &clip);
        assert_eq!((&*placed.name, placed.start, placed.length, placed.source_offset()), ("Line pickup", 2_000, 300, 300));
        assert_eq!(placed.source(), Some(source));
        assert_eq!(soundcraft_mix::render_clips(session, track, placed.range()), expected);

        let path = folder.0.join("Captured.scraft");
        soundcraft_engine::io::save_session(engine, path.to_str().unwrap()).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session(&mut reopened, path).unwrap();
        let saved = soundcraft_engine::captured_clips::list(reopened.session()).next().unwrap();
        assert_eq!((&*saved.name, saved.length, saved.source_offset()), ("Line pickup", 300, 300));
        assert_eq!(soundcraft_mix::render_clips(reopened.session(), track, soundcraft_time::Range::new(2_000, 2_300)), expected,);
    }

    #[test]
    fn midi_import_can_reopen_a_clip_list_phrase_and_place_it_at_the_destination_tempo() {
        use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence, Smf, SmfTrack, write_smf};
        use soundcraft_model::ClipContent;

        let folder = TestFolder::new("soundcraft-midi-clip-list");
        let file = folder.0.join("Phrase.mid");
        let sequence = Sequence {
            notes: vec![Note { channel: 3, pitch: 61, velocity: 98, release_velocity: 70, muted: false, start: 120, length: 480 }],
            ctrls: vec![CtrlEvent { channel: 3, kind: CtrlKind::Cc(11), tick: 200, value: 101 }],
            ..Default::default()
        };
        let smf = Smf { tracks: vec![SmfTrack { name: "Pickup phrase".into(), sequence: sequence.clone() }], ..Default::default() };
        std::fs::write(&file, write_smf(&smf).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Existing MIDI"));
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(file.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_midi", "File > Import > MIDI...");
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(900.0, 700.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                crate::dialogs::show(app, &ui.ctx().clone());
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::ComboBox, "Create tracks as").click();
        h.run_steps(2);
        h.get_by_label("Clip List only").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "OK").click();
        h.run_steps(2);
        assert!(h.state().dialogs.open_name().is_none(), "{:?}", h.state().ui.status);
        let session = h.state().engine.session();
        assert_eq!(session.tracks.len(), 1);
        assert!(session.track(track).unwrap().clips().is_empty());
        assert_eq!(soundcraft_engine::captured_clips::list(session).count(), 1);

        let path = folder.0.join("Reusable.scraft");
        soundcraft_engine::io::save_session(&mut h.state_mut().engine, path.to_str().unwrap()).unwrap();
        soundcraft_engine::io::open_session(&mut h.state_mut().engine, path).unwrap();
        h.state_mut().engine.session_mut().tempo.set_tempo(0, 60.0).unwrap();
        h.state_mut().run("edit.select", json!({"tracks": [track], "start": 48_000})).unwrap();
        h.run_steps(3);
        open_clip_context_menu(&mut h, "Captured clip Pickup phrase");
        h.get_by_label("Place on Selected Track").click();
        h.run_steps(3);
        let session = h.state().engine.session();
        let [placed] = session.track(track).unwrap().clips() else { panic!("expected one placed MIDI clip") };
        assert_eq!((&*placed.name, placed.start, placed.length), ("Pickup phrase", 48_000, 30_000));
        let ClipContent::Midi { sequence: placed_sequence } = &placed.content else { panic!("expected MIDI content") };
        assert_eq!(*placed_sequence, sequence);
        assert_eq!(soundcraft_engine::captured_clips::list(session).count(), 1);
    }

    #[test]
    fn clip_rows_list_every_clip_in_track_order_and_filter_by_name() {
        let mut s = Session::default();
        for names in [["Kick 1", "Snare 1"], ["Kick 2", "Tom"]] {
            let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
            for (i, n) in names.into_iter().enumerate() {
                let c = Clip::audio(s.new_clip_id(), n, SourceId(1), 0, i as i64 * 100, 100);
                s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(c);
            }
        }
        let names = |rows: Vec<ClipRow>| -> Vec<String> {
            rows.into_iter()
                .filter_map(|r| match r {
                    ClipRow::Clip { track, clip } => Some(s.tracks[track].clips()[clip].name.clone()),
                    ClipRow::Source(_) | ClipRow::Picture(_) => None,
                })
                .collect()
        };
        assert_eq!(names(clip_rows(&s, "", ClipListOptions::default())), ["Kick 1", "Snare 1", "Kick 2", "Tom"]);
        assert_eq!(names(clip_rows(&s, "kick", ClipListOptions::default())), ["Kick 1", "Kick 2"]);
        assert!(clip_rows(&s, "cowbell", ClipListOptions::default()).is_empty());
    }

    #[test]
    fn clip_list_category_filters_compose_with_the_name_query() {
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Drums"));
        let rate = s.sample_rate.hz();
        for (i, name) in ["Kick", "Snare"].into_iter().enumerate() {
            let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; 128]] };
            let source = soundcraft_engine::io::add_source(s, &format!("{name} file.wav"), buffer, None, soundcraft_model::FileFormat::Wav);
            let clip = Clip::audio(s.new_clip_id(), format!("{name} edit"), source, 32, i as i64 * 100, 64);
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        let revision = engine.revision;
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(install_clip_list_test_context)
            .with_size(vec2(320.0, 400.0))
            .build_ui_state(|ui, app| clip_list(app, ui), app);
        h.run_steps(2);
        h.get_by_role_and_label(Role::TextInput, "Find Clips").click();
        h.run_steps(2);
        h.event(egui::Event::Text("kick".into()));
        h.run_steps(2);

        for (label, files, clips) in [("Whole Files Only", true, false), ("Edited Clips Only", false, true), ("All Clips and Files", true, true)] {
            h.get_by_role_and_label(Role::Button, "Clip List Options").click();
            h.run_steps(2);
            h.get_by_label(label).click();
            h.run_steps(2);
            assert_eq!(h.query_by_role_and_label(Role::Button, "Whole file Kick file (1ch)").is_some(), files);
            assert_eq!(h.query_by_role_and_label(Role::Button, "Clip Kick edit").is_some(), clips);
            assert!(h.query_by_role_and_label(Role::Button, "Whole file Snare file (1ch)").is_none());
            assert!(h.query_by_role_and_label(Role::Button, "Clip Snare edit").is_none());
            assert_eq!(h.state().engine.revision, revision);
        }
    }

    #[test]
    fn edit_selection_follows_clip_list_only_when_enabled_in_preferences() {
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Selection fixture"));
        let first = Clip::audio(s.new_clip_id(), "First", SourceId(1), 0, 100, 50);
        let second = Clip::audio(s.new_clip_id(), "Second", SourceId(1), 50, 250, 50);
        let [first_id, second_id] = [first.id, second.id];
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.extend([first, second]);
        engine.execute("edit.select", &json!({"track": track, "start": 400, "end": 500})).unwrap();
        let original = engine.session().edit.clone();
        let revision = engine.revision;
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        app.ui.preferences_page = crate::preferences::PreferencesPage::Editing;
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(1280.0, 1000.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                crate::preferences::show(app, &ui.ctx().clone());
            },
            app,
        );
        let toggle_preference = |h: &mut Harness<'_, SoundApp>| {
            h.state_mut().ui.show_preferences = true;
            h.run_steps(4);
            h.get_by_label("Edit Selection Follows Clip List Selection").click();
            h.run_steps(2);
            h.get_by_label("OK").click();
            h.run_steps(4);
        };

        toggle_preference(&mut h);
        assert!(!h.state().ui.edit_selection_follows_clip_list);
        h.get_by_label("Clip First").click();
        h.run_steps(3);
        assert_eq!(h.get_by_label("Clip First").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.state().engine.session().edit, original);
        assert_eq!(h.state().engine.revision, revision);

        h.state_mut().run("edit.select", json!({"clips": [second_id]})).unwrap();
        h.run_steps(3);
        assert_eq!(h.get_by_label("Clip Second").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.get_by_label("Clip First").accesskit_node().toggled(), Some(Toggled::False));

        toggle_preference(&mut h);
        assert!(h.state().ui.edit_selection_follows_clip_list);
        h.get_by_label("Clip First").click();
        h.run_steps(3);
        let edit = &h.state().engine.session().edit;
        assert_eq!(edit.selected_clips, [first_id]);
        assert_eq!(edit.selected_tracks, [track]);
        assert_eq!(edit.selection, soundcraft_time::Range::new(100, 150));
        assert_eq!(h.get_by_label("Clip First").accesskit_node().toggled(), Some(Toggled::True));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn clip_list_auditions_only_the_chosen_source_channel_without_changing_the_arrangement() {
        let mut engine = soundcraft_engine::Engine::default();
        let session = engine.session_mut();
        let rate = session.sample_rate.hz();
        let add_source = |s: &mut Session, name, channels| {
            let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels };
            soundcraft_engine::io::add_source(s, name, buffer, None, soundcraft_model::FileFormat::Wav)
        };
        add_source(session, "Stereo audition.wav", vec![vec![0.25; 512], vec![-0.5; 512]]);
        let arrangement_audio = add_source(session, "Timeline.wav", vec![vec![0.8; 512]]);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Existing track"));
        let id = session.new_clip_id();
        let clip = Clip::audio(id, "Existing clip", arrangement_audio, 0, 0, 512);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        engine.execute("edit.select", &json!({"clips": [id]})).unwrap();
        let revision = engine.revision;
        let before = engine.session_arc();
        let (player, mut render) = soundcraft_playback::Player::callback_fixture(before.clone());
        player.locate(123);
        let app = SoundApp::new(engine, Some(player), crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(install_clip_list_test_context)
            .with_size(vec2(640.0, 400.0))
            .build_ui_state(|ui, app| clip_list(app, ui), app);
        h.run_steps(2);
        let mut pcm = [1.0; 64];
        render(&mut pcm);
        assert_eq!(pcm, [0.0; 64]);
        for (channel, sample) in [("Channel 1", 0.25), ("Channel 2", -0.5)] {
            open_clip_context_menu(&mut h, "Whole file Stereo audition (2ch)");
            h.get_by_label("Audition Channel").click();
            h.run_steps(3);
            h.get_by_label(channel).click();
            h.run_steps(3);
            render(&mut pcm);
            assert_eq!(pcm, [sample * std::f32::consts::FRAC_1_SQRT_2; 64]);
        }
        open_clip_context_menu(&mut h, "Whole file Stereo audition (2ch)");
        h.get_by_label("Stop Audition").click();
        h.run_steps(2);
        render(&mut pcm);
        assert_eq!(pcm, [0.0; 64]);

        let app = h.state();
        assert_eq!(app.engine.revision, revision);
        assert!(std::sync::Arc::ptr_eq(&before, &app.engine.session_arc()));
        let player = app.player.as_ref().unwrap();
        assert!(!player.is_playing());
        assert_eq!(player.position(), 123);
    }

    #[test]
    fn clip_list_sorts_by_start_and_name_with_stable_ties_and_selection() {
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        for clips in [[("Zulu", 100), ("apple", 300)], [("Echo", 100), ("apricot", 200)]] {
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
            for (name, start) in clips {
                let clip = Clip::audio(s.new_clip_id(), name, SourceId(1), 0, start, 50);
                s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
            }
        }
        let selected = s.tracks[1].clips()[0].id;
        engine.execute("edit.select", &json!({"clips": [selected]})).unwrap();
        let revision = engine.revision;
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(install_clip_list_test_context)
            .with_size(vec2(320.0, 400.0))
            .build_ui_state(|ui, app| clip_list(app, ui), app);
        h.run_steps(2);

        for (label, expected) in [
            ("Sort by Timeline Start", ["Zulu", "Echo", "apricot", "apple"]),
            ("Sort by Name", ["apple", "apricot", "Echo", "Zulu"]),
            ("Track Order", ["Zulu", "apple", "Echo", "apricot"]),
        ] {
            h.get_by_role_and_label(Role::Button, "Clip List Options").click();
            h.run_steps(2);
            h.get_by_label(label).click();
            h.run_steps(2);
            let top = expected.map(|name| h.get_by_role_and_label(Role::Button, &format!("Clip {name}")).rect().top());
            assert!(top.windows(2).all(|pair| pair[0] < pair[1]));
            assert_eq!(h.get_by_label("Clip Echo").accesskit_node().toggled(), Some(Toggled::True));
            assert_eq!(h.state().engine.session().edit.selected_clips, [selected]);
            assert_eq!(h.state().engine.revision, revision);
        }
    }

    #[test]
    fn hiding_video_clip_list_rows_keeps_audio_midi_and_timeline_content() {
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        let audio = Clip::audio(s.new_clip_id(), "Audio cue", SourceId(1), 0, 0, 120);
        let video = Clip::video(s.new_clip_id(), "Picture cue", SourceId(2), 0, 100, 180);
        let midi = Clip::midi(s.new_clip_id(), "MIDI cue", 200, 150, soundcraft_midi::Sequence::default());
        s.edit.selected_clips = vec![video.id];
        for (kind, clip) in [(TrackKind::Audio, audio), (TrackKind::Video, video), (TrackKind::Midi, midi)] {
            let track = s.add_track(kind, ChannelFormat::Mono, None);
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        }
        let before = engine.session_arc();
        let revision = engine.revision;
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(install_clip_list_test_context)
            .with_size(vec2(320.0, 400.0))
            .build_ui_state(|ui, app| clip_list(app, ui), app);
        h.run_steps(2);
        h.get_by_label("Clip Picture cue");

        for picture_visible in [false, true] {
            h.get_by_role_and_label(Role::Button, "Clip List Options").click();
            h.run_steps(2);
            h.get_by_role_and_label(Role::CheckBox, "Hide Video Clips").click();
            h.run_steps(2);
            h.get_by_label("Clip Audio cue");
            h.get_by_label("Clip MIDI cue");
            assert_eq!(h.query_by_label("Clip Picture cue").is_some(), picture_visible);
            assert_eq!(h.state().engine.revision, revision);
            assert!(std::sync::Arc::ptr_eq(&h.state().engine.session_arc(), &before));
        }
    }

    #[test]
    fn batch_rename_from_clip_list_uses_the_multi_selection() {
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Fixture"));
        let clips = [("First", 0), ("Second", 100), ("Other", 200)].map(|(name, at)| Clip::audio(s.new_clip_id(), name, SourceId(1), 0, at, 64));
        let [first, second, other] = clips.each_ref().map(|clip| clip.id);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.extend(clips);
        let undo = engine.undo_history().len();
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(800.0, 600.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                crate::dialogs::show(app, &ui.ctx().clone());
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Clip First").click();
        h.run_steps(2);
        let pos = h.get_by_label("Clip Second").rect().center();
        let modifiers = egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE };
        h.event(egui::Event::ModifiersChanged(modifiers));
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers });
            h.run_steps(1);
        }
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        h.run_steps(2);
        assert_eq!(h.state().engine.session().edit.selected_clips, [first, second]);

        open_clip_context_menu(&mut h, "Clip First");
        h.get_by_label("Batch Rename…").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Prefix").click();
        h.run_steps(2);
        h.event(egui::Event::Text("Scene ".into()));
        h.run_steps(2);
        h.get_by_label("Rename").click();
        h.run_steps(3);
        h.get_by_label("Clip Scene First");
        h.get_by_label("Clip Scene Second");
        assert_eq!(h.state().engine.session().find_clip(other).unwrap().1.name, "Other");
        assert_eq!(h.state().engine.undo_history().len(), undo + 1);
    }

    #[test]
    fn reveal_from_clip_list_selects_saved_source_and_reports_missing_path() {
        let dir = TestFolder::new("soundcraft-clip-reveal");
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source fixture"));
        let rate = s.sample_rate.hz();
        let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; 128]] };
        let id = soundcraft_engine::io::add_source(s, "Reveal.wav", buffer, None, soundcraft_model::FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Trimmed audio", id, 25, 0, 50);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let session = dir.0.join("Reveal.scraft");
        soundcraft_engine::io::save_session(&mut engine, session.to_str().unwrap()).unwrap();
        let source = soundcraft_engine::io::audio_source_file(&engine, id).unwrap();
        let label = format!("🔊 {}", source.file_name().unwrap().to_string_lossy());
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(800.0, 600.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                super::super::windows::show(app, &ui.ctx().clone());
            },
            app,
        );
        h.run_steps(3);
        let reveal = |h: &mut Harness<'_, SoundApp>| {
            open_clip_context_menu(h, "Clip Trimmed audio");
            h.get_by_label("Reveal Source in Workspace").click();
            h.run_steps(3);
        };
        reveal(&mut h);
        assert_eq!(std::path::Path::new(&h.state().ui.workspace_dir), source.parent().unwrap());
        assert_eq!(h.get_by_label(&label).accesskit_node().toggled(), Some(Toggled::True));

        std::fs::remove_file(&source).unwrap();
        let previous = dir.0.to_str().unwrap();
        h.state_mut().ui.show_workspace = false;
        h.state_mut().ui.workspace_dir = previous.to_owned();
        h.run_steps(2);
        reveal(&mut h);
        assert_eq!(h.state().ui.workspace_dir, previous);
        assert!(!h.state().ui.show_workspace);
        assert!(h.state().ui.status.contains(source.to_str().unwrap()));
    }

    #[test]
    fn clip_list_source_properties_keep_original_file_values_separate_from_the_clip_range() {
        let dir = TestFolder::new("soundcraft-source-properties");
        let path = dir.0.join("Original.wav");
        let buffer = craft_audio::AudioBuffer { sample_rate: 44_100, channels: vec![vec![0.1; 4_410]] };
        std::fs::write(&path, craft_audio::encode(&buffer, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.session_mut().sample_rate = soundcraft_time::SampleRate::HZ_48000;
        let result = engine.execute("file.import_audio", &json!({"path": path.to_str().unwrap()})).unwrap();
        engine.execute("edit.trim_clip", &json!({"clip": result["imported"][0]["clip"], "start": 1000, "end": 3000})).unwrap();
        let revision = engine.revision;
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(800.0, 600.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                crate::dialogs::show(app, &ui.ctx().clone());
            },
            app,
        );
        h.run_steps(3);
        let inspect = |h: &mut Harness<'_, SoundApp>| {
            open_clip_context_menu(h, "Clip Original");
            h.get_by_label("Source Properties…").click();
            h.run_steps(3);
            assert_eq!(h.state().dialogs.open_name(), Some("source_properties"));
        };
        inspect(&mut h);
        for _ in 0..80 {
            if h.query_by_label("44100 Hz").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            h.run_steps(1);
        }
        for label in ["Original Sample Rate", "44100 Hz", "Original File Frames", "4410", "48000 Hz", "1000 samples", "2000 samples"] {
            h.get_by_label(label);
        }
        h.get_by_label(path.to_str().unwrap());
        assert_eq!(h.state().engine.revision, revision);

        // Loaded properties add grid rows and move the Close button on the next layout pass.
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Close").click();
        h.run_steps(3);
        assert_eq!(h.state().dialogs.open_name(), None);
        std::fs::remove_file(path).unwrap();
        inspect(&mut h);
        h.get_by_label_contains("Audio source file is unavailable");
        h.get_by_label("2000 samples");
        assert_eq!(h.state().engine.revision, revision);
    }

    #[test]
    fn clip_list_shows_saved_field_recorder_tags_from_a_polyphonic_wave() {
        let dir = TestFolder::new("soundcraft-field-recorder");
        let path = dir.0.join("Random filename.wav");
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.1; 4096], vec![-0.2; 4096]] };
        let mut bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        let xml = br#"<BWFXML><SCENE>18C</SCENE><TAKE>07</TAKE><TRACK_LIST>
            <TRACK><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Boom</NAME></TRACK>
            <TRACK><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>Lav two</NAME></TRACK></TRACK_LIST></BWFXML>"#;
        bytes.extend_from_slice(b"iXML");
        bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        bytes.extend_from_slice(xml);
        if !xml.len().is_multiple_of(2) {
            bytes.push(0);
        }
        let riff_length = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff_length.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_audio", &json!({"path": path})).unwrap();
        let (bundle, _) = soundcraft_engine::io::session_bundle(engine.session()).unwrap();
        std::fs::remove_file(path).unwrap();
        soundcraft_engine::io::open_session_bytes(&mut engine, "Field take.scraftz", &bundle).unwrap();
        let revision = engine.revision;
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder().with_context_setup(install_clip_list_test_context).with_size(vec2(800.0, 600.0)).build_ui_state(
            |ui, app| {
                clip_list(app, ui);
                crate::dialogs::show(app, &ui.ctx().clone());
            },
            app,
        );
        h.run_steps(3);
        open_clip_context_menu(&mut h, "Clip Random filename");
        h.get_by_label("Source Properties…").click();
        h.run_steps(3);
        for label in ["Field Recorder Metadata", "Scene", "18C", "Take", "07", "Channel 1", "Boom", "Channel 2", "Lav two"] {
            h.get_by_label(label);
        }
        assert_eq!(h.state().engine.revision, revision);
    }
}
