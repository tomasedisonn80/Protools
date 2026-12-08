use super::{SoundApp, TrackId, Value, bounce, json, menus};

impl SoundApp {
    pub(crate) fn set_pan_merged(&mut self, track: TrackId, index: usize, pan: f32, key: &str) {
        let params = json!({
            "track": track, "pan": pan, "index": index, "absolute_group_pan": self.ui.absolute_group_pan,
            "gesture": self.is_playing() && self.live_automation_writes_allowed(),
        });
        if let Ok(result) = self.engine.execute_merged("mix.pan", &params, key)
            && let (Some(at), Some(tracks)) = (result["automation_at"].as_i64(), result["written_tracks"].as_array())
        {
            let param = if index == 0 { "pan" } else { "pan2" };
            for id in tracks.iter().filter_map(Value::as_u64) {
                let track = TrackId(id);
                self.record_written_span(track, param.into(), None, at);
                if self.engine.session().track(track).is_some_and(|track| track.mixer.automation_mode == soundcraft_model::AutomationMode::Write) {
                    self.wrote_tracks.insert(track);
                }
            }
        }
    }

    pub(crate) fn session_output_channels(&self) -> u16 {
        self.player.as_ref().filter(|player| !player.silent).map_or(0, |player| player.output_route_channels().min(1024))
    }

    /// Run a command; errors go to the status line. Returns the result.
    pub fn run(&mut self, id: &str, mut params: Value) -> Result<Value, String> {
        let _language = crate::localization::enter(self.ui.language);
        self.engine.set_preserve_preamp_gains_on_open(self.ui.preserve_preamp_gains_on_open);
        let shared = soundcraft_engine::shared_project::replaces_session(id);
        let replacing = shared || matches!(id, "session.new" | "session.open" | "session.close" | "session.revert");
        if replacing && bounce::refuses_session_switch(self) {
            return Err(self.ui.status.clone());
        }
        if let Some(r) = menus::run_ui_command(self, id, &params) {
            return r;
        }
        if matches!(id, "stem.clear" | "stem.separate") {
            crate::stem_window::cleanup(self);
        }
        if id == "setup.io_auxiliary_routes" && !params.as_object().is_none_or(serde_json::Map::is_empty) {
            if self.engine.transport.recording {
                return Err(crate::localization::text("stop recording before changing the audio device").into());
            }
        }
        if id == "event.retrospective_record" && params.get("notes").is_none() {
            params["notes"] = serde_json::json!(self.recent_midi_notes());
        }
        if matches!(id, "setup.compare_session_output_map" | "setup.restore_session_output_map")
            && (params.is_null() || params.is_object())
            && params.get("output_channels").is_none()
        {
            params["output_channels"] = json!(self.session_output_channels());
        }
        if id == "session.new" && (params.is_null() || params.is_object()) && params.get("renderer_monitor_default").is_none() {
            params["renderer_monitor_default"] = json!(self.ui.renderer_monitor_default);
        }
        if id == "mix.record_arm"
            && self.ui.release_input_on_disarm
            && let Some(params) = params.as_object_mut()
        {
            params.entry("release_input_on_disarm").or_insert(Value::Bool(true));
        }
        if matches!(id, "view.zoom_fit" | "view.zoom_fit_all") {
            self.apply_zoom_fit_parameters(&mut params);
        }
        if id == "view.waveform_match" {
            self.apply_waveform_reference(&mut params);
        }
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        crate::ara_editor::before_save(self, id)?;
        if id.starts_with("session.save") {
            self.prepare_session_save(id, &mut params);
        }
        if id.starts_with("session.save")
            || id.starts_with("file.bounce")
            || matches!(
                id,
                "shared_project.save_revision"
                    | "shared_project.save_checkpoint"
                    | "shared_project.create"
                    | "shared_project.export_local"
                    | "file.export_adm_presentations"
            )
            || matches!(id, "track.save_preset" | "mix.insert_move" | "mix.insert_copy")
        {
            // Third-party plugins keep state the session can't see: store it first.
            self.capture_plugin_states();
        }
        if matches!(id, "mix.insert_settings_copy" | "mix.insert_settings_paste") {
            self.capture_plugin_states();
        }
        if id == "mix.insert_active" {
            self.capture_insert_before_deactivation(&params);
        }
        if id == "mix.insert" {
            self.apply_insert_defaults(&mut params);
        }
        if id == "mix.pan"
            && let Some(params) = params.as_object_mut()
        {
            params.entry("absolute_group_pan").or_insert(Value::Bool(self.ui.absolute_group_pan));
        }
        if id == "mix.volume" && self.volume_preview_controls().is_some() {
            return self.preview_volume_command(&params);
        }
        if matches!(id, "mix.insert_param" | "mix.pan")
            && !self.live_automation_writes_allowed()
            && params.get("gesture").and_then(Value::as_bool) == Some(true)
        {
            params["gesture"] = Value::Bool(false);
        }
        if id == "mix.automation_mode" {
            self.apply_trim_mode_change(&mut params);
        }
        // Capture the preference in the command so recovery uses the naming policy from the edit.
        if id == "edit.separate"
            && self.ui.auto_name_separated_clips
            && params.get("number_pieces").is_none()
            && (params.is_null() || params.is_object())
        {
            params["number_pieces"] = Value::Bool(true);
        }
        if id == "markers.add" {
            self.apply_marker_creation_defaults(&mut params);
        }
        if matches!(id, "clip.gain_nudge_up" | "clip.gain_nudge_down") && params.get("step_db").is_none() && (params.is_null() || params.is_object())
        {
            params["step_db"] = Value::from(self.ui.clip_gain_nudge_db);
        }
        self.apply_editing_preferences(id, &mut params);
        match self.engine.execute(id, &params) {
            Ok(v) => {
                if id == "setup.io_auxiliary_routes" && !params.as_object().is_none_or(serde_json::Map::is_empty) {
                    self.reset_audio_input();
                }
                self.update_after_command(id, &v);
                self.update_preset_comparisons(id, &params, &v);
                if id == "session.new" {
                    self.note_new_session_location();
                }
                if replacing {
                    // Note indices and gestures belong to the old session's clips (#443).
                    self.document_replaced();
                }
                if id == "session.open" || shared {
                    self.after_open(&v);
                }
                if shared {
                    crate::dialogs::shared_projects::report(self, &v);
                }
                if replacing || (id.starts_with("session.save") && !self.engine.is_dirty()) {
                    self.release_autosave(false);
                }
                if id == "session.close" && self.ui.launcher_after_close {
                    self.dialogs.set(crate::dialogs::Dialog::SessionLauncher);
                }
                if (id == "edit.undo" && v["undone"] == true) || (id == "edit.redo" && v["redone"] == true) {
                    self.midi.clear_selection();
                }
                Ok(v)
            }
            Err(e) => {
                self.ui.status = crate::localization::error_text(&e.to_string());
                log::warn!("{id}: {e}");
                Err(e.to_string())
            }
        }
    }
    fn update_after_command(&mut self, id: &str, result: &Value) {
        match id {
            "edit.tool" => self.cancel_zoom_once(),
            "track.playlist_cycle_range" | "track.playlist_audition" => self.refresh_playback_monitor(),
            "workspace.place_catalog_placeholder" => {
                if let Ok(source) = serde_json::from_value(result["source"].clone()) {
                    self.catalog_audio.enroll(source);
                }
            }
            "automation.track_safe" if result["changed"].as_u64().unwrap_or(0) > 0 => self.discard_safe_automation_gestures(),
            "automation.lane_state" => self.discard_safe_automation_gestures(),
            "app.quit" => self.quit_requested = true,
            "options.scrolling" => {
                // Re-selecting a scrolling mode resumes playhead follow.
                self.edit_layout.follow_hold = false;
            }
            "view.zoom_toggle_cancel" if result["canceled"] == true => self.edit_layout.forget_zoom_back(),
            "view.zoom_fit_all" => {
                self.edit_layout.tempo_editor.viewport = None;
                self.midi.fit_pitches();
            }
            "track.clear_clip_indicators" => {
                self.meters.values_mut().chain([&mut self.main_meter]).for_each(|meter| {
                    meter.clip = false;
                    meter.clip_age = 0.0;
                });
                self.video.reset_presentation();
            }
            "edit.paste" => {
                if let Some(shift) = result["frame_alignment"]["audio_shift_samples"].as_i64().filter(|&shift| shift != 0) {
                    let samples = shift.unsigned_abs();
                    self.ui.status = if shift < 0 {
                        crate::localized_format!("Pasted audio and picture {samples} samples earlier to align to a video frame.", samples = samples)
                    } else {
                        crate::localized_format!("Pasted audio and picture {samples} samples later to align to a video frame.", samples = samples)
                    };
                }
            }
            _ => {}
        }
    }

    fn apply_trim_mode_change(&mut self, params: &mut Value) {
        if self.ui.trim_coalesce == crate::preferences::TrimCoalesce::ExitTrim
            && let Some(params) = params.as_object_mut()
        {
            params.entry("coalesce_trim_on_exit").or_insert(Value::Bool(true));
        }
        if params["coalesce_trim_on_exit"] == true {
            self.finish_trim_before_mode_change(params);
        }
    }

    fn apply_zoom_fit_parameters(&self, params: &mut Value) {
        let Some(params) = params.as_object_mut() else { return };
        let [left, _, right, _] = self.edit_layout.timeline;
        let width = right - left;
        if width.is_finite() && width > 0.0 {
            params.entry("width_px").or_insert_with(|| Value::from(width));
        }
        params.entry("min_duration_seconds").or_insert_with(|| Value::from(self.ui.edit_length_seconds));
    }

    fn apply_waveform_reference(&self, params: &mut Value) {
        let Some(params) = params.as_object_mut().filter(|params| !params.contains_key("track")) else { return };
        let session = self.engine.session();
        let reference = self.edit_layout.rows.iter().enumerate().find(|(index, (id, row))| {
            self.edit_layout.visible_row(*index, *row).is_some()
                && session.track(TrackId(*id)).is_some_and(|track| track.kind == soundcraft_model::TrackKind::Audio && session.track_shown(track))
        });
        if let Some((_, (track, _))) = reference {
            params.insert("track".into(), Value::from(*track));
        }
    }

    fn prepare_session_save(&mut self, command: &str, params: &mut Value) {
        self.engine.session_backup_limit = self.ui.historical_checkpoints.keep_backups;
        if matches!(command, "session.save" | "session.save_as") && (params.is_null() || params.is_object()) {
            params["window_configurations"] = json!(crate::windows::portable_configurations(&self.ui));
            params["pending_audio_imports"] = json!(self.imports.pending(self.doc_epoch));
        }
    }

    fn note_new_session_location(&mut self) {
        let Some(location) = self.engine.path.as_deref().and_then(|path| std::path::Path::new(path).parent()?.parent()?.to_str()) else { return };
        self.recent_changed |= crate::recent::note(&mut self.ui.session_locations, location);
    }

    fn after_open(&mut self, result: &Value) {
        // An explicit open counts even when it reopens the current path.
        self.recent_seen = None;
        self.note_recent_session();
        if let Some(path) = result["transfer_copy"].as_str() {
            self.ui.status = crate::localized_format!("Copied and opened the session at {path}.", path = path);
        }
        if result["io_problems"]["complete"].as_bool() == Some(false) {
            self.ui.show_io_setup = true;
            self.ui.status = crate::localization::text("The session has routing problems. Review them in Setup › I/O.").into();
        }
        match result["writer_access"].as_str() {
            Some("separate_copy_required") => {
                self.ui.status =
                    crate::localization::text("Another client is editing this session. Use Save As to keep your changes in a separate file.").into()
            }
            Some("protected") => self.ui.status = crate::localization::text("This session is protected from another writer while it is open.").into(),
            _ => {}
        }
        let plugins = serde_json::from_value::<Vec<soundcraft_engine::io::MissingPlugin>>(result["missing_plugins"].clone()).unwrap_or_default();
        if let Some(path) = result["recovery"]["path"].as_str() {
            let rows = result["recovery"]["audio"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    Some((entry["original"].as_str()?.to_owned(), entry["copy"].as_str()?.to_owned(), entry["collision"].as_bool().unwrap_or(false)))
                })
                .collect();
            self.dialogs.set(crate::dialogs::Dialog::RecoveredMedia { path: path.to_owned(), rows, missing_plugins: plugins });
        } else if !plugins.is_empty() {
            self.dialogs.open_missing_plugins(&self.engine, plugins);
        }
    }

    fn apply_insert_defaults(&self, params: &mut Value) {
        let Some(object) = params.as_object_mut() else { return };
        if self.ui.auto_arm_plugin_automation {
            object.entry("auto_arm").or_insert(Value::Bool(true));
        }
        if !object.contains_key("params")
            && !object.contains_key("preset")
            && let Some(plugin) = object.get("plugin").and_then(Value::as_str)
            && let Some(preset) = self.ui.insert_default_presets.get(plugin)
            && let Some(info) = crate::mix_window::plugin_info(plugin)
        {
            // A newer catalog may have removed some of the preset's original parameters.
            let values: serde_json::Map<_, _> = preset
                .params
                .iter()
                .filter(|(name, _)| info.param(name).is_some())
                .map(|(name, value)| (name.clone(), Value::from(*value)))
                .collect();
            object.insert("params".into(), Value::Object(values));
            object.insert("preset".into(), Value::from(preset.name.clone()));
        }
    }

    fn apply_marker_creation_defaults(&self, params: &mut Value) {
        if !(params.is_null() || params.is_object()) {
            return;
        }
        if self.ui.auto_name_memory_locations && self.is_playing() && params.get("kind").and_then(Value::as_str) != Some("none") {
            if params.get("name_from_position").is_none() {
                params["name_from_position"] = Value::Bool(true);
            }
            // Recovery replays the actual location rather than depending on the host playhead.
            if params.get("kind").and_then(Value::as_str) != Some("selection")
                && ["at", "start", "end"].into_iter().all(|key| params.get(key).is_none())
            {
                params["at"] = Value::from(self.engine.transport.position);
            }
        }
        if self.ui.auto_marker_color && params.get("auto_color").is_none() {
            params["auto_color"] = Value::Bool(true);
        }
    }

    fn apply_editing_preferences(&self, id: &str, params: &mut Value) {
        if matches!(id, "file.import_wave_slices" | "file.import_rex")
            && let Some(params) = params.as_object_mut()
        {
            params.entry("fade_ms").or_insert(json!(self.ui.sliced_loop_fade_ms));
            params.entry("fade_shape").or_insert(json!(self.ui.sliced_loop_fade_shape.label()));
        }
        if id == "edit.separate"
            && self.ui.preserve_fades_when_editing
            && params.get("preserve_fades").is_none()
            && (params.is_null() || params.is_object())
        {
            params["preserve_fades"] = Value::Bool(true);
        }
        if id == "session.new" && self.ui.auto_click_track {
            if params.is_null() {
                *params = serde_json::json!({});
            }
            if let Some(params) = params.as_object_mut() {
                params.entry("create_click_track").or_insert(Value::Bool(true));
            }
        }
        if matches!(id, "track.new" | "track.new_from_last") && (self.ui.new_tracks_tick_timebase || self.ui.new_audio_tracks_elastic != "none") {
            apply_track_defaults(params, id == "track.new" && self.ui.new_tracks_tick_timebase, &self.ui.new_audio_tracks_elastic);
        }
        if matches!(id, "track.playlist_new" | "track.playlist_duplicate")
            && self.ui.new_playlists_at_top
            && (params.is_null() || params.is_object())
            && params.get("at_top").is_none()
        {
            params["at_top"] = Value::Bool(true);
        }
        if matches!(id, "edit.copy_to_target_playlist" | "edit.move_to_target_playlist")
            && self.ui.show_target_playlists_after_send
            && (params.is_null() || params.is_object())
            && params.get("show_target").is_none()
        {
            params["show_target"] = Value::Bool(true);
        }
    }
}

fn apply_track_defaults(params: &mut Value, ticks: bool, elastic: &str) {
    if params.is_null() {
        *params = serde_json::json!({});
    }
    if let Some(rows) = params.get_mut("rows") {
        if let Some(rows) = rows.as_array_mut() {
            for row in rows {
                default_track_row(row, ticks, elastic);
            }
        }
    } else {
        default_track_row(params, ticks, elastic);
    }
}

fn default_track_row(row: &mut Value, ticks: bool, elastic: &str) {
    use soundcraft_model::TrackKind;
    let Some(params) = row.as_object_mut() else { return };
    let kind = params.get("kind").and_then(Value::as_str).and_then(TrackKind::from_id).unwrap_or(TrackKind::Audio);
    if ticks && kind != TrackKind::Video {
        params.entry("timebase").or_insert_with(|| Value::from("ticks"));
    }
    if kind == TrackKind::Audio && elastic != "none" && soundcraft_engine::feature_names::ELASTIC_ALGORITHMS.contains(&elastic) {
        params.entry("elastic").or_insert_with(|| Value::from(elastic));
    }
}
