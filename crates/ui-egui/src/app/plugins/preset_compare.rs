use crate::SoundApp;
use serde_json::{Value, json};
use soundcraft_engine::cmd;
use soundcraft_model::{Insert, Session, TrackId};
use std::sync::Arc;

pub(crate) struct PresetComparison {
    recalled: Insert,
    auditioning: bool,
}

const PRESET_DWELL: f64 = 2.0;

/// One plug-in editor's transient scan through compatible parameter presets.
pub(crate) struct PresetCycle {
    target: (TrackId, usize),
    presets: Vec<Insert>,
    index: usize,
    next_at: f64,
}

impl PresetCycle {
    fn current(&self) -> &Insert {
        &self.presets[self.index]
    }
}

fn overlay(session: &mut Arc<Session>, (track, slot): (TrackId, usize), preset: &Insert) {
    if session.track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).is_some_and(|insert| insert.plugin == preset.plugin)
        && let Some(insert) = Arc::make_mut(session).track_mut(track).and_then(|track| track.mixer.inserts[slot].as_mut())
    {
        insert.params.clone_from(&preset.params);
        insert.state.clone_from(&preset.state);
    }
}

impl SoundApp {
    pub(crate) fn start_preset_cycle(&mut self, target: (TrackId, usize), presets: Vec<Insert>) {
        self.preset_cycle = Some(PresetCycle { target, presets, index: 0, next_at: self.uptime + PRESET_DWELL });
        self.refresh_playback_monitor();
    }

    pub(crate) fn current_preset_cycle(&self, target: (TrackId, usize)) -> Option<&str> {
        self.preset_cycle.as_ref().filter(|cycle| cycle.target == target).map(|cycle| cycle.current().preset.as_str())
    }

    pub(crate) fn finish_preset_cycle(&mut self, target: (TrackId, usize), commit: bool) -> Result<Value, String> {
        if self.current_preset_cycle(target).is_none() {
            return Err(crate::localization::text("No preset audition is running").into());
        }
        let Some(cycle) = self.preset_cycle.take() else {
            return Err(crate::localization::text("No preset audition is running").into());
        };
        let (track, slot) = target;
        let preset = cycle.current();
        let result = if commit {
            self.run("mix.insert_params", json!({"track": track, "slot": slot, "params": preset.params, "preset": preset.preset}))
        } else {
            Ok(json!({"preset": preset.preset}))
        };
        self.refresh_playback_monitor();
        result
    }

    pub(crate) fn tick_preset_cycle(&mut self, ctx: &egui::Context) {
        let Some(cycle) = &mut self.preset_cycle else { return };
        if self.uptime >= cycle.next_at {
            cycle.index = (cycle.index + 1) % cycle.presets.len();
            cycle.next_at = self.uptime + PRESET_DWELL;
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after_secs((cycle.next_at - self.uptime) as f32);
            return;
        }
        ctx.request_repaint_after_secs(PRESET_DWELL as f32);
        self.refresh_playback_monitor();
    }

    fn comparable_preset(&self, track: TrackId, slot: usize) -> Option<&PresetComparison> {
        let compare = self.preset_comparisons.get(&(track, slot))?;
        let insert = self.engine.session().track(track)?.mixer.inserts.get(slot)?.as_ref()?;
        (insert.plugin == compare.recalled.plugin).then_some(compare)
    }

    pub(crate) fn can_compare_preset(&self, track: TrackId, slot: usize) -> bool {
        self.comparable_preset(track, slot).is_some()
    }

    pub(crate) fn preset_is_auditioning(&self, track: TrackId, slot: usize) -> bool {
        self.current_preset_cycle((track, slot)).is_some() || self.comparable_preset(track, slot).is_some_and(|compare| compare.auditioning)
    }

    pub(crate) fn toggle_preset_audition(&mut self, track: TrackId, slot: usize) {
        if self.can_compare_preset(track, slot)
            && let Some(compare) = self.preset_comparisons.get_mut(&(track, slot))
        {
            compare.auditioning = !compare.auditioning;
            self.refresh_playback_monitor();
        }
    }

    pub(crate) fn stop_closed_preset_auditions(&mut self) {
        let mut changed = false;
        for (target, compare) in &mut self.preset_comparisons {
            if compare.auditioning && !self.ui.plugin_windows.contains(target) {
                compare.auditioning = false;
                changed = true;
            }
        }
        if self.preset_cycle.as_ref().is_some_and(|cycle| !self.ui.plugin_windows.contains(&cycle.target)) {
            self.preset_cycle = None;
            changed = true;
        }
        if changed {
            self.refresh_playback_monitor();
        }
    }

    pub(crate) fn overlay_recalled_presets(&self, session: &mut Arc<Session>) {
        for (&target, compare) in &self.preset_comparisons {
            if compare.auditioning {
                overlay(session, target, &compare.recalled);
            }
        }
        if let Some(cycle) = &self.preset_cycle {
            overlay(session, cycle.target, cycle.current());
        }
    }

    pub(crate) fn update_preset_comparisons(&mut self, id: &str, params: &Value, result: &Value) {
        if id == "mix.insert" || id == "mix.session_preset_load" || id == "mix.insert_params" && params["preset"].is_string() {
            if let Some(track) = result["track"].as_u64().map(TrackId)
                && let Some(slot) = cmd::insert_slot(&result["slot"])
                && let Some(recalled) = self.engine.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).cloned()
            {
                self.cancel_preset_cycle_at((track, slot));
                self.preset_comparisons.insert((track, slot), PresetComparison { recalled, auditioning: false });
            }
            return;
        }

        if matches!(id, "edit.undo" | "edit.redo") && self.preset_cycle.take().is_some() {
            self.refresh_playback_monitor();
        }
        if matches!(id, "mix.insert_remove" | "mix.insert_move" | "mix.insert_copy")
            && let Ok(tracks) = cmd::tracks_required(&self.engine, id, params)
            && let Some(&track) = tracks.first()
        {
            let to = cmd::track_param(&self.engine, id, params, "to_track").ok().flatten().unwrap_or(track);
            if id != "mix.insert_copy"
                && let Some(slot) = cmd::insert_slot(&params[if id == "mix.insert_move" { "from" } else { "slot" }])
            {
                self.cancel_preset_cycle_at((track, slot));
                self.preset_comparisons.remove(&(track, slot));
            }
            if let Some(slot) = cmd::insert_slot(&params["to"]) {
                self.cancel_preset_cycle_at((to, slot));
                self.preset_comparisons.remove(&(to, slot));
            }
        }
    }

    fn cancel_preset_cycle_at(&mut self, target: (TrackId, usize)) {
        if self.current_preset_cycle(target).is_some() {
            self.preset_cycle = None;
            self.refresh_playback_monitor();
        }
    }
}
