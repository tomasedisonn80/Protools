use crate::SoundApp;
use serde_json::Value;
use soundcraft_engine::cmd;
use soundcraft_model::{Insert, Session, TrackId};
use std::sync::Arc;

pub(crate) struct PresetComparison {
    recalled: Insert,
    auditioning: bool,
}

impl SoundApp {
    fn comparable_preset(&self, track: TrackId, slot: usize) -> Option<&PresetComparison> {
        let compare = self.preset_comparisons.get(&(track, slot))?;
        let insert = self.engine.session().track(track)?.mixer.inserts.get(slot)?.as_ref()?;
        (insert.plugin == compare.recalled.plugin).then_some(compare)
    }

    pub(crate) fn can_compare_preset(&self, track: TrackId, slot: usize) -> bool {
        self.comparable_preset(track, slot).is_some()
    }

    pub(crate) fn preset_is_auditioning(&self, track: TrackId, slot: usize) -> bool {
        self.comparable_preset(track, slot).is_some_and(|compare| compare.auditioning)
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
        if changed {
            self.refresh_playback_monitor();
        }
    }

    pub(crate) fn overlay_recalled_presets(&self, session: &mut Arc<Session>) {
        for (&(track, slot), compare) in &self.preset_comparisons {
            if compare.auditioning
                && session
                    .track(track)
                    .and_then(|track| track.mixer.inserts.get(slot))
                    .and_then(Option::as_ref)
                    .is_some_and(|insert| insert.plugin == compare.recalled.plugin)
                && let Some(insert) = Arc::make_mut(session).track_mut(track).and_then(|track| track.mixer.inserts[slot].as_mut())
            {
                insert.params.clone_from(&compare.recalled.params);
                insert.state.clone_from(&compare.recalled.state);
            }
        }
    }

    pub(crate) fn update_preset_comparisons(&mut self, id: &str, params: &Value, result: &Value) {
        if id == "mix.insert" || id == "mix.session_preset_load" || id == "mix.insert_params" && params["preset"].is_string() {
            if let Some(track) = result["track"].as_u64().map(TrackId)
                && let Some(slot) = cmd::insert_slot(&result["slot"])
                && let Some(recalled) = self.engine.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).cloned()
            {
                self.preset_comparisons.insert((track, slot), PresetComparison { recalled, auditioning: false });
            }
            return;
        }

        if matches!(id, "mix.insert_remove" | "mix.insert_move" | "mix.insert_copy")
            && let Ok(tracks) = cmd::tracks_required(&self.engine, id, params)
            && let Some(&track) = tracks.first()
        {
            let to = cmd::track_param(&self.engine, id, params, "to_track").ok().flatten().unwrap_or(track);
            if id != "mix.insert_copy"
                && let Some(slot) = cmd::insert_slot(&params[if id == "mix.insert_move" { "from" } else { "slot" }])
            {
                self.preset_comparisons.remove(&(track, slot));
            }
            if let Some(slot) = cmd::insert_slot(&params["to"]) {
                self.preset_comparisons.remove(&(to, slot));
            }
        }
    }
}
