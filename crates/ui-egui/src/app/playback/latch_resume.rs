use super::{SoundApp, TrackId};
use crate::SavedLatchPass;
use soundcraft_model::AutoParam;

impl SoundApp {
    pub(super) fn remember_resumable_latch(&mut self) {
        let mut punch_at = None;
        let mut controls = std::collections::BTreeSet::new();
        for ((id, key), written) in &self.latched_curves {
            let (Some(first), Some(_), Some(param)) = (written.first_at, written.last_at, AutoParam::parse(key)) else { continue };
            let Some(track) = self.engine.session().track(*id) else { continue };
            if self.control_is_latched(track, &param) && self.latch_prime_value(*id, &param).is_some() {
                punch_at = Some(punch_at.map_or(first, |earliest: i64| earliest.min(first)));
                controls.insert((id.0, param));
            }
        }
        if let Some(punch_at) = punch_at {
            self.saved_latch_pass = Some(SavedLatchPass { punch_at, controls });
        }
    }

    pub(crate) fn can_prepare_saved_latch(&self) -> bool {
        !self.is_playing()
            && self.ui.allow_latch_prime_in_stop
            && self
                .saved_latch_pass
                .as_ref()
                .is_some_and(|pass| pass.controls.iter().any(|(id, param)| self.latch_prime_value(TrackId(*id), param).is_some()))
    }

    pub(super) fn prepare_saved_latch(&mut self) -> Result<(), String> {
        if !self.can_prepare_saved_latch() {
            return Err("Stop playback and enable Latch priming to resume a pass with writable controls.".into());
        }
        let Some(pass) = &self.saved_latch_pass else { return Ok(()) };
        self.latch_primes = pass.controls.iter().filter(|(id, param)| self.latch_prime_value(TrackId(*id), param).is_some()).cloned().collect();
        self.latch_punch_at = Some(pass.punch_at);
        Ok(())
    }
}
