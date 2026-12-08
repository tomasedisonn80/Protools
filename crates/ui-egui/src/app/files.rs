use super::{SoundApp, midi_editor};
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

pub(crate) struct CheckpointSchedule {
    document: u64,
    origin: Option<String>,
    minutes: u32,
    due: web_time::Instant,
    revision: Option<u64>,
    pending: Option<Receiver<Result<(), String>>>,
}

impl SoundApp {
    /// The open document was replaced outside [`Self::run`] (Recover, a session the browser read
    /// as bytes). Screenshot requests admitted for the old document must never receive the new
    /// one's pixels, so every replacement path bumps the epoch.
    pub(crate) fn document_replaced(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.unlink_transport();
        self.doc_epoch = self.doc_epoch.wrapping_add(1);
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        crate::ara_editor::close(self);
        crate::stem_window::cleanup(self);
        #[cfg(not(target_arch = "wasm32"))]
        self.video_output.disable();
        #[cfg(not(target_arch = "wasm32"))]
        self.network_surface.disconnect();
        #[cfg(not(target_arch = "wasm32"))]
        crate::tempo_sync::disconnect(self);
        if self.ui.audio.aux_input.is_some() || soundcraft_model::io_paths::auxiliary_endpoint(&self.engine.session().edit, false).is_some() {
            self.reset_audio_input();
        }
        crate::import::resume_saved(self);
        self.plugin_window_ids.clear();
        self.preset_comparisons.clear();
        self.cancel_zoom_once();
        self.edit_layout.discard_zoom_drag();
        self.computer_keyboard.release(self.midi_inputs.as_ref());
        self.preset_cycle = None;
        self.midi_chase_started = false;
        self.midi_chase_lock_frames = None;
        self.instrument_midi_learning = None;
        if let Some(inputs) = &self.midi_inputs {
            inputs.feed().timecode(None);
            inputs.feed().take_surface_actions(None);
            inputs.feed().instrument_controls(false, true);
        }
        self.catalog_audio.reset(self.engine.session());
        self.workspace_windows.stop_previews(self.player.as_ref());
        crate::dialogs::stop_fade_audition(self);
        if let Some(player) = &self.player {
            player.stop_note_audition();
        }
        // Note indices and gestures belong to the old session's clips (#443); every document
        // replacement (run, Recover, a session the browser read) goes through here.
        self.midi = midi_editor::MidiEditorState::default();
        self.midi_clipboard = None;
        self.clip_list_selection = None;
        self.playlist_visibility = Default::default();
        self.dialogs.session_replaced();
        // Routing controls belong to the old session. New tracks can reuse the same ids.
        self.ui.output_windows.clear();
        self.ui.send_windows.clear();
        self.meter_snapshot.output_delay_samples = None;
        self.bus_users_filter = None;
        self.clear_latch_primes();
        self.saved_latch_pass = None;
        self.held_mutes.clear();
        self.volume_preview = None;
        self.automation_write_end = None;
    }

    /// The session is modified, or a plugin editor gesture still holds a state the session hasn't
    /// taken (see `editor_states_due`): both read the plugins' states before autosaving.
    pub(crate) fn has_unsaved_changes(&self) -> bool {
        self.engine.is_dirty() || !self.editor_states.is_empty()
    }

    /// Every two minutes, copy a modified session to the autosave folder (not while recording).
    /// Timed by the wall clock: egui's stands still while the window is hidden.
    pub(crate) fn autosave(&mut self) {
        let Some(dir) = self.autosave_dir.clone() else { return };
        let last = *self.last_autosave.get_or_insert_with(std::time::Instant::now);
        if last.elapsed().as_secs() < 120 || !self.has_unsaved_changes() || self.engine.transport.recording {
            return;
        }
        self.last_autosave = Some(std::time::Instant::now());
        self.capture_plugin_states();
        self.autosave_to(&dir);
    }

    /// Autosave a modified session within a second of every change, also while recording. The
    /// plugins' own state reaches the session every two minutes (`autosave`).
    pub(super) fn autosave_changes(&mut self) {
        if let Some(e) = self.autosaver.as_ref().and_then(soundcraft_engine::autosave::Autosaver::failure) {
            self.ui.status = crate::localized_format!("Autosave failed: {e}", e = e);
        }
        if self.autosave_dir.is_none() || self.engine.revision == self.autosaved_rev {
            return;
        }
        self.autosaved_rev = self.engine.revision;
        if !self.engine.is_dirty() {
            self.release_autosave(false);
        } else if let Some(root) = self.autosave_dir.clone() {
            self.queue_autosave(root);
        }
    }

    /// Give dirty revisions independent snapshots at the configured cadence.
    pub(super) fn session_checkpoints(&mut self) {
        let prefs = self.ui.historical_checkpoints;
        let Some(autosave_root) = self.autosave_dir.clone().filter(|_| prefs.enabled) else {
            self.checkpoint_schedule = None;
            return;
        };
        let minutes = prefs.minutes.clamp(1, crate::preferences::CheckpointPreferences::MAX_MINUTES);
        let interval = Duration::from_secs(u64::from(minutes) * 60);
        let now = self.clock_now();
        let mut schedule = self
            .checkpoint_schedule
            .take()
            .filter(|schedule| schedule.document == self.doc_epoch && schedule.origin == self.engine.path && schedule.minutes == minutes)
            .unwrap_or_else(|| CheckpointSchedule {
                document: self.doc_epoch,
                origin: self.engine.path.clone(),
                minutes,
                due: now + interval,
                revision: None,
                pending: None,
            });
        if let Some(result) = schedule.pending.as_ref().map(Receiver::try_recv) {
            let completed = !matches!(result, Err(TryRecvError::Empty));
            let error = match result {
                Ok(Ok(())) | Err(TryRecvError::Empty) => None,
                Ok(Err(error)) => Some(error),
                Err(TryRecvError::Disconnected) => Some(crate::localization::text("The autosave thread stopped.").to_owned()),
            };
            if completed {
                schedule.pending = None;
            }
            if let Some(error) = error {
                schedule.revision = None;
                self.ui.status = crate::localized_format!("Session checkpoint failed: {error}", error = error);
            }
        }
        if now >= schedule.due {
            schedule.due = now + interval;
            if schedule.pending.is_none()
                && !self.engine.transport.recording
                && self.has_unsaved_changes()
                && (schedule.revision != Some(self.engine.revision) || !self.editor_states.is_empty())
            {
                self.capture_plugin_states();
                if schedule.revision != Some(self.engine.revision) {
                    let root = self
                        .engine
                        .path
                        .as_deref()
                        .and_then(|file| Path::new(file).parent())
                        .map_or_else(|| autosave_root.join("Checkpoints"), |parent| parent.join("Backups").join("Checkpoints"));
                    let writer = self.autosaver.get_or_insert_with(|| soundcraft_engine::autosave::Autosaver::new(autosave_root));
                    schedule.pending =
                        Some(writer.checkpoint_with_retention(root, self.engine.session_arc(), self.engine.path.clone(), prefs.keep_backups));
                    schedule.revision = Some(self.engine.revision);
                }
            }
        }
        self.checkpoint_schedule = Some(schedule);
    }

    /// Hand the session to the autosaver for its folder under `root`.
    pub(super) fn queue_autosave(&mut self, root: std::path::PathBuf) {
        self.autosaved_rev = self.engine.revision;
        let w = self.autosaver.get_or_insert_with(|| soundcraft_engine::autosave::Autosaver::new(root));
        if self.track_punches.is_empty() {
            w.write(self.engine.session_arc(), self.engine.path.clone(), self.take_plan.clone());
        } else {
            let plans = self.track_punches.values().map(super::TrackPunch::recovery_plan).collect();
            w.write_recordings(self.engine.session_arc(), self.engine.path.clone(), plans);
        }
    }

    /// Write the session to its own folder under `root` and wait for it; false when that failed.
    fn autosave_to(&mut self, root: &std::path::Path) -> bool {
        self.queue_autosave(root.to_path_buf());
        let Some(w) = &self.autosaver else { return false };
        let written = w.flush();
        if let Err(e) = &written {
            self.ui.status = crate::localized_format!("Autosave failed: {e}", e = e);
        }
        written.is_ok()
    }

    /// Autosave now, if the app has an autosave folder.
    fn write_autosave(&mut self) -> bool {
        self.autosave_dir.clone().is_some_and(|root| self.autosave_to(&root))
    }

    /// Done with this session's autosave folder: keep it for the next launch, or delete it.
    pub(super) fn release_autosave(&mut self, keep: bool) {
        if let Some(w) = &self.autosaver {
            w.close(keep);
        }
    }

    /// Done with the open session. Unsaved changes stay in its autosave folder for the next
    /// launch, unless the user quit with SoundCraft's Quit; a take still recording is finished
    /// and always stays.
    pub fn close_autosave(&mut self) {
        let recording = self.engine.transport.recording;
        if recording {
            self.stop_play();
        }
        let keep = self.has_unsaved_changes() && (recording || !self.quit_requested);
        if keep {
            self.capture_plugin_states();
            self.write_autosave();
        }
        self.release_autosave(keep);
        if let Some(w) = &self.autosaver {
            let _ = w.flush();
        }
    }

    /// Run part of a frame. If it panics, the session is autosaved (once per change) and the app
    /// carries on instead of quitting.
    pub fn guarded(&mut self, f: impl FnOnce(&mut SoundApp)) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))).is_ok() || self.panic_rev == self.engine.revision {
            return;
        }
        self.panic_rev = self.engine.revision;
        let saved = self.engine.is_dirty() && self.write_autosave();
        self.ui.status = if saved {
            crate::localization::text(
                "SoundCraft hit an internal error (see the log). Your changes were autosaved: save them, then restart SoundCraft.",
            )
            .into()
        } else {
            crate::localization::text("SoundCraft hit an internal error (see the log). Restart SoundCraft to be safe.").into()
        };
    }

    /// Replace the open session with unsaved work an earlier run left behind.
    pub fn recover(&mut self, left: &soundcraft_engine::autosave::Leftover) {
        if self.engine.transport.recording {
            self.ui.status = crate::localization::text("Stop recording before recovering other work.").into();
            return;
        }
        self.close_autosave();
        match soundcraft_engine::autosave::recover(&mut self.engine, left) {
            Ok(missing) => {
                self.document_replaced();
                if self.write_autosave() {
                    soundcraft_engine::autosave::discard(left);
                }
                self.ui.status = match missing.len() {
                    0 => crate::localized_format!("Recovered “{name}”. Save it to keep the changes.", name = left.name),
                    n => crate::localized_format!(
                        "Recovered “{name}”, but {n} audio file(s) are missing. Save it to keep the changes.",
                        name = left.name,
                        n = n
                    ),
                };
            }
            Err(e) => self.ui.status = crate::localized_format!("Couldn't recover “{name}”: {e}", name = left.name, e = e),
        }
    }

    /// The most recent autosave, if any.
    pub fn latest_autosave(&self) -> Option<std::path::PathBuf> {
        let dir = self.autosave_dir.as_ref()?;
        let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
        for d in std::fs::read_dir(dir).ok()?.flatten() {
            for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let p = f.path();
                if p.extension().and_then(std::ffi::OsStr::to_str) == Some("scraft")
                    && let Ok(m) = f.metadata().and_then(|m| m.modified())
                    && best.as_ref().is_none_or(|(t, _)| m > *t)
                {
                    best = Some((m, p));
                }
            }
        }
        best.map(|(_, p)| p)
    }
}
